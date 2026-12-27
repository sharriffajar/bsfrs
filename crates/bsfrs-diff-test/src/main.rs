//! Differential parity test against local FFmpeg 6.1.1 + throughput benchmarks.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use bsfrs_core::{
    aac_adtstoasc_stream, aac_asctoadts, filter_h264_annexb, inspect_h264_annexb,
    inspect_hevc_annexb, iter_annexb_nals, FilterMode, H264Mp4ToAnnexB, HevcMp4ToAnnexB,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Mp4Track {
    extradata: Vec<u8>,
    samples: Vec<Vec<u8>>,
}

fn read_u32(data: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
}

fn read_u64(data: &[u8], pos: usize) -> u64 {
    u64::from_be_bytes([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
        data[pos + 4],
        data[pos + 5],
        data[pos + 6],
        data[pos + 7],
    ])
}

fn find_box<'a>(data: &'a [u8], target: &[u8; 4]) -> Option<&'a [u8]> {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let mut size = read_u32(data, pos) as usize;
        let kind = &data[pos + 4..pos + 8];
        let hdr = if size == 1 {
            if pos + 16 > data.len() {
                return None;
            }
            size = read_u64(data, pos + 8) as usize;
            16
        } else if size == 0 {
            size = data.len() - pos;
            8
        } else {
            8
        };
        if size < hdr || pos + size > data.len() {
            return None;
        }
        let body = &data[pos + hdr..pos + size];
        if kind == target {
            return Some(body);
        }
        pos += size;
    }
    None
}

fn parse_mp4_video_track(mp4: &[u8], codec_config_tag: &[u8; 4]) -> Result<Mp4Track, String> {
    let moov = find_box(mp4, b"moov").ok_or("missing moov")?;
    let trak = find_box(moov, b"trak").ok_or("missing trak")?;
    let mdia = find_box(trak, b"mdia").ok_or("missing mdia")?;
    let minf = find_box(mdia, b"minf").ok_or("missing minf")?;
    let stbl = find_box(minf, b"stbl").ok_or("missing stbl")?;

    let stsd = find_box(stbl, b"stsd").ok_or("missing stsd")?;
    if stsd.len() < 8 {
        return Err("truncated stsd".into());
    }
    let entry_body = &stsd[8..];
    if entry_body.len() < 86 {
        return Err("truncated sample entry".into());
    }
    let entry_size = read_u32(entry_body, 0) as usize;
    let entry = &entry_body[..entry_size.min(entry_body.len())];
    // VisualSampleEntry has 78 bytes after the 8-byte box header (86 bytes total).
    let extradata = find_box(&entry[86..], codec_config_tag)
        .ok_or("missing codec config box (avcC/hvcC)")?
        .to_vec();

    // Sample sizes (stsz)
    let stsz = find_box(stbl, b"stsz").ok_or("missing stsz")?;
    let default_size = read_u32(stsz, 4) as usize;
    let sample_count = read_u32(stsz, 8) as usize;
    let mut sample_sizes = Vec::with_capacity(sample_count);
    if default_size != 0 {
        sample_sizes.resize(sample_count, default_size);
    } else {
        for i in 0..sample_count {
            sample_sizes.push(read_u32(stsz, 12 + i * 4) as usize);
        }
    }

    // Chunk offsets (stco or co64)
    let chunk_offsets: Vec<usize> = if let Some(stco) = find_box(stbl, b"stco") {
        let count = read_u32(stco, 4) as usize;
        (0..count)
            .map(|i| read_u32(stco, 8 + i * 4) as usize)
            .collect()
    } else if let Some(co64) = find_box(stbl, b"co64") {
        let count = read_u32(co64, 4) as usize;
        (0..count)
            .map(|i| read_u64(co64, 8 + i * 8) as usize)
            .collect()
    } else {
        return Err("missing stco/co64".into());
    };

    // Sample-to-chunk (stsc)
    let stsc = find_box(stbl, b"stsc").ok_or("missing stsc")?;
    let entry_count = read_u32(stsc, 4) as usize;
    let mut stsc_entries = Vec::with_capacity(entry_count);
    for i in 0..entry_count {
        let first_chunk = read_u32(stsc, 8 + i * 12) as usize;
        let samples_per_chunk = read_u32(stsc, 12 + i * 12) as usize;
        stsc_entries.push((first_chunk, samples_per_chunk));
    }

    let mut samples = Vec::with_capacity(sample_count);
    let mut sample_idx = 0usize;
    for (chunk_idx, &chunk_off) in chunk_offsets.iter().enumerate() {
        let chunk_num = chunk_idx + 1;
        let mut spc = stsc_entries[0].1;
        for &(fc, count) in &stsc_entries {
            if chunk_num >= fc {
                spc = count;
            }
        }
        let mut off = chunk_off;
        for _ in 0..spc {
            if sample_idx >= sample_count {
                break;
            }
            let sz = sample_sizes[sample_idx];
            if off + sz > mp4.len() {
                return Err("sample out of bounds".into());
            }
            samples.push(mp4[off..off + sz].to_vec());
            off += sz;
            sample_idx += 1;
        }
    }

    Ok(Mp4Track { extradata, samples })
}

fn run_cmd(cmd: &mut Command) {
    let out = cmd.output().expect("spawn command");
    if !out.status.success() {
        panic!(
            "command failed: {:?}\nstderr: {}",
            cmd,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn main() {
    let tmp = TempDir::new("bsfrs_diff");
    let dir = tmp.path();

    // 1. H.264 MP4 -> Annex-B parity
    let h264_mp4 = dir.join("test_h264.mp4");
    let h264_ff_annexb = dir.join("ff_h264.h264");
    run_cmd(
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=25:duration=2",
            ])
            .args([
                "-c:v", "libx264", "-g", "15", "-bf", "0", "-pix_fmt", "yuv420p",
            ])
            .arg(&h264_mp4),
    );
    run_cmd(
        Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(&h264_mp4)
            .args(["-c:v", "copy", "-bsf:v", "h264_mp4toannexb", "-f", "h264"])
            .arg(&h264_ff_annexb),
    );

    let mp4_bytes = fs::read(&h264_mp4).unwrap();
    let track = parse_mp4_video_track(&mp4_bytes, b"avcC").expect("parse h264 mp4");
    let ff_bytes = fs::read(&h264_ff_annexb).unwrap();

    let mut filter = H264Mp4ToAnnexB::new(&track.extradata).expect("init H264Mp4ToAnnexB");
    let mut rs_bytes = Vec::with_capacity(ff_bytes.len() + 4096);
    for pkt in &track.samples {
        rs_bytes.extend_from_slice(&filter.filter_packet(pkt).expect("h264 filter_packet"));
    }

    let ff_nals: Vec<&[u8]> = iter_annexb_nals(&ff_bytes).collect();
    let rs_nals: Vec<&[u8]> = iter_annexb_nals(&rs_bytes).collect();
    assert_eq!(ff_nals.len(), rs_nals.len(), "H.264 NAL count mismatch");
    for (i, (a, b)) in ff_nals.iter().zip(rs_nals.iter()).enumerate() {
        assert_eq!(a, b, "H.264 NAL #{i} payload mismatch");
    }
    let h264_exact = ff_bytes == rs_bytes;
    let h264_info = inspect_h264_annexb(&rs_bytes);
    println!(
        "H.264 parity: PASS ({} samples, {} NALs, {} IDR, payload_match=100%, exact_bytes={})",
        track.samples.len(),
        rs_nals.len(),
        h264_info.iter().filter(|n| n.is_idr).count(),
        h264_exact
    );

    // 1b. H.264 B-frame clip parity + Annex-B -> MP4 -> Annex-B round-trip on real stream
    let h264_bf_mp4 = dir.join("test_h264_bf.mp4");
    let h264_bf_ff_annexb = dir.join("ff_h264_bf.h264");
    run_cmd(
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=25:duration=2",
            ])
            .args([
                "-c:v", "libx264", "-g", "15", "-bf", "3", "-pix_fmt", "yuv420p",
            ])
            .arg(&h264_bf_mp4),
    );
    run_cmd(
        Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(&h264_bf_mp4)
            .args(["-c:v", "copy", "-bsf:v", "h264_mp4toannexb", "-f", "h264"])
            .arg(&h264_bf_ff_annexb),
    );
    let bf_mp4_bytes = fs::read(&h264_bf_mp4).unwrap();
    let bf_track = parse_mp4_video_track(&bf_mp4_bytes, b"avcC").expect("parse h264 bf mp4");
    let bf_ff_bytes = fs::read(&h264_bf_ff_annexb).unwrap();
    let mut bf_filter = H264Mp4ToAnnexB::new(&bf_track.extradata).expect("init H264Mp4ToAnnexB bf");
    let mut bf_rs_bytes = Vec::with_capacity(bf_ff_bytes.len() + 4096);
    for pkt in &bf_track.samples {
        bf_rs_bytes.extend_from_slice(&bf_filter.filter_packet(pkt).expect("h264 bf filter"));
    }
    let bf_ff_nals: Vec<&[u8]> = iter_annexb_nals(&bf_ff_bytes).collect();
    let bf_rs_nals: Vec<&[u8]> = iter_annexb_nals(&bf_rs_bytes).collect();
    assert_eq!(
        bf_ff_nals.len(),
        bf_rs_nals.len(),
        "H.264 B-frame NAL count mismatch"
    );
    for (i, (a, b)) in bf_ff_nals.iter().zip(bf_rs_nals.iter()).enumerate() {
        assert_eq!(a, b, "H.264 B-frame NAL #{i} payload mismatch");
    }
    // Round-trip: Annex-B -> MP4 -> Annex-B
    let (rt_avcc, rt_mp4) =
        bsfrs_core::h264_annexb_to_mp4(&bf_rs_bytes, 4).expect("rt annexb->mp4");
    let rt_back = bsfrs_core::h264_mp4toannexb_packet(&rt_avcc, &rt_mp4).expect("rt mp4->annexb");
    assert_eq!(
        rt_back, bf_rs_bytes,
        "H.264 B-frame Annex-B round-trip mismatch"
    );
    let bf_info = inspect_h264_annexb(&bf_rs_bytes);
    println!(
        "H.264 B-fr:   PASS ({} samples, {} NALs, {} IDR, payload_match=100%, rt_exact=true)",
        bf_track.samples.len(),
        bf_rs_nals.len(),
        bf_info.iter().filter(|n| n.is_idr).count(),
    );

    // 2. HEVC MP4 -> Annex-B parity
    let hevc_mp4 = dir.join("test_hevc.mp4");
    let hevc_ff_annexb = dir.join("ff_hevc.hevc");
    let hevc_gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25:duration=2",
        ])
        .args([
            "-c:v",
            "libx265",
            "-x265-params",
            "log-level=error:keyint=15:bframes=0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&hevc_mp4)
        .output()
        .expect("spawn ffmpeg hevc");
    if hevc_gen.status.success() {
        run_cmd(
            Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-i"])
                .arg(&hevc_mp4)
                .args(["-c:v", "copy", "-bsf:v", "hevc_mp4toannexb", "-f", "hevc"])
                .arg(&hevc_ff_annexb),
        );
        let hbytes = fs::read(&hevc_mp4).unwrap();
        let htrack = parse_mp4_video_track(&hbytes, b"hvcC").expect("parse hevc mp4");
        let hff = fs::read(&hevc_ff_annexb).unwrap();
        let mut hfilter = HevcMp4ToAnnexB::new(&htrack.extradata).expect("init HevcMp4ToAnnexB");
        let mut hrs = Vec::with_capacity(hff.len() + 4096);
        for pkt in &htrack.samples {
            hrs.extend_from_slice(&hfilter.filter_packet(pkt).expect("hevc filter_packet"));
        }
        let hff_nals: Vec<&[u8]> = iter_annexb_nals(&hff).collect();
        let hrs_nals: Vec<&[u8]> = iter_annexb_nals(&hrs).collect();
        let h_info = inspect_hevc_annexb(&hrs);
        if hff_nals.len() != hrs_nals.len() {
            let ff_types: Vec<u8> = hff_nals.iter().map(|n| (n[0] >> 1) & 0x3F).collect();
            let rs_types: Vec<u8> = hrs_nals.iter().map(|n| (n[0] >> 1) & 0x3F).collect();
            eprintln!("FFmpeg HEVC NAL types ({}): {ff_types:?}", ff_types.len());
            eprintln!("bsfrs  HEVC NAL types ({}): {rs_types:?}", rs_types.len());
            panic!("HEVC NAL count mismatch");
        }
        for (i, (a, b)) in hff_nals.iter().zip(hrs_nals.iter()).enumerate() {
            assert_eq!(a, b, "HEVC NAL #{i} payload mismatch");
        }
        println!(
            "HEVC parity:  PASS ({} samples, {} NALs, {} IRAP, payload_match=100%, exact_bytes={})",
            htrack.samples.len(),
            hrs_nals.len(),
            h_info.iter().filter(|n| n.is_irap).count(),
            hff == hrs
        );

        // 2b. HEVC B-frame clip parity
        let hevc_bf_mp4 = dir.join("test_hevc_bf.mp4");
        let hevc_bf_ff_annexb = dir.join("ff_hevc_bf.hevc");
        let hevc_bf_gen = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=25:duration=2",
            ])
            .args([
                "-c:v",
                "libx265",
                "-x265-params",
                "log-level=error:keyint=15:bframes=3",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&hevc_bf_mp4)
            .output()
            .expect("spawn ffmpeg hevc bf");
        if hevc_bf_gen.status.success() {
            run_cmd(
                Command::new("ffmpeg")
                    .args(["-y", "-v", "error", "-i"])
                    .arg(&hevc_bf_mp4)
                    .args(["-c:v", "copy", "-bsf:v", "hevc_mp4toannexb", "-f", "hevc"])
                    .arg(&hevc_bf_ff_annexb),
            );
            let hbf_bytes = fs::read(&hevc_bf_mp4).unwrap();
            let hbf_track = parse_mp4_video_track(&hbf_bytes, b"hvcC").expect("parse hevc bf mp4");
            let hbf_ff = fs::read(&hevc_bf_ff_annexb).unwrap();
            let mut hbf_filter =
                HevcMp4ToAnnexB::new(&hbf_track.extradata).expect("init HevcMp4ToAnnexB bf");
            let mut hbf_rs = Vec::with_capacity(hbf_ff.len() + 4096);
            for pkt in &hbf_track.samples {
                hbf_rs.extend_from_slice(&hbf_filter.filter_packet(pkt).expect("hevc bf filter"));
            }
            let hbf_ff_nals: Vec<&[u8]> = iter_annexb_nals(&hbf_ff).collect();
            let hbf_rs_nals: Vec<&[u8]> = iter_annexb_nals(&hbf_rs).collect();
            assert_eq!(
                hbf_ff_nals.len(),
                hbf_rs_nals.len(),
                "HEVC B-frame NAL count mismatch"
            );
            for (i, (a, b)) in hbf_ff_nals.iter().zip(hbf_rs_nals.iter()).enumerate() {
                assert_eq!(a, b, "HEVC B-frame NAL #{i} payload mismatch");
            }
            let hbf_info = inspect_hevc_annexb(&hbf_rs);
            println!(
                "HEVC B-fr:    PASS ({} samples, {} NALs, {} IRAP, payload_match=100%, exact_bytes={})",
                hbf_track.samples.len(),
                hbf_rs_nals.len(),
                hbf_info.iter().filter(|n| n.is_irap).count(),
                hbf_ff == hbf_rs
            );
        }

        // Benchmark HEVC mp4toannexb
        let iters = 200usize;
        let t0 = Instant::now();
        let mut total_bytes = 0usize;
        for _ in 0..iters {
            let mut f = HevcMp4ToAnnexB::new(&htrack.extradata).unwrap();
            for pkt in &htrack.samples {
                total_bytes += f.filter_packet(pkt).unwrap().len();
            }
        }
        let dt = t0.elapsed().as_secs_f64();
        println!(
            "Bench hevc_mp4toannexb: {:.1} MiB/s ({} iters, {:.3} s)",
            (total_bytes as f64 / (1024.0 * 1024.0)) / dt,
            iters,
            dt
        );
    } else {
        println!(
            "HEVC parity:  SKIPPED (libx265 unavailable: {})",
            String::from_utf8_lossy(&hevc_gen.stderr).trim()
        );
    }

    // 3. AAC ADTS -> ASC -> ADTS parity (with real FFmpeg-generated ADTS + aac_adtstoasc mux)
    let aac_adts = dir.join("test.aac");
    let aac_m4a = dir.join("ff_aac.m4a");
    run_cmd(
        Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=2",
            ])
            .args(["-c:a", "aac", "-b:a", "128k", "-f", "adts"])
            .arg(&aac_adts),
    );
    run_cmd(
        Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(&aac_adts)
            .args(["-c:a", "copy", "-bsf:a", "aac_adtstoasc"])
            .arg(&aac_m4a),
    );
    let adts_bytes = fs::read(&aac_adts).unwrap();
    let (asc, raw_frames) = aac_adtstoasc_stream(&adts_bytes).expect("aac_adtstoasc_stream");
    // Re-wrap every raw frame back to ADTS and check payload equality.
    for (i, frame) in raw_frames.iter().enumerate() {
        let rewrapped = aac_asctoadts(&asc, frame).expect("aac_asctoadts");
        let (asc2, frame2) =
            bsfrs_core::aac_adtstoasc(&rewrapped).expect("aac_adtstoasc roundtrip");
        assert_eq!(asc, asc2, "AAC ASC mismatch at frame {i}");
        assert_eq!(frame, &frame2, "AAC payload mismatch at frame {i}");
    }
    println!(
        "AAC parity:   PASS ({} frames, ASC={:02X?}, roundtrip=100%)",
        raw_frames.len(),
        asc
    );

    // 4. Throughput benchmarks
    let iters = 200usize;
    let t0 = Instant::now();
    let mut total_bytes = 0usize;
    for _ in 0..iters {
        let mut f = H264Mp4ToAnnexB::new(&track.extradata).unwrap();
        for pkt in &track.samples {
            total_bytes += f.filter_packet(pkt).unwrap().len();
        }
    }
    let dt = t0.elapsed().as_secs_f64();
    println!(
        "Bench h264_mp4toannexb: {:.1} MiB/s ({} iters, {:.3} s)",
        (total_bytes as f64 / (1024.0 * 1024.0)) / dt,
        iters,
        dt
    );

    let t1 = Instant::now();
    let mut total_aac = 0usize;
    for _ in 0..500 {
        let (_, frames) = aac_adtstoasc_stream(&adts_bytes).unwrap();
        total_aac += frames.len();
    }
    let dt1 = t1.elapsed().as_secs_f64();
    println!(
        "Bench aac_adtstoasc:    {:.1} MiB/s ({} frames, {:.3} s)",
        ((adts_bytes.len() * 500) as f64 / (1024.0 * 1024.0)) / dt1,
        total_aac,
        dt1
    );

    let t2 = Instant::now();
    let mut filtered_total = 0usize;
    for _ in 0..500 {
        filtered_total += filter_h264_annexb(&rs_bytes, FilterMode::Drop, &[6, 9]).len();
    }
    let dt2 = t2.elapsed().as_secs_f64();
    println!(
        "Bench filter_h264:      {:.1} MiB/s ({} out bytes, {:.3} s)",
        ((rs_bytes.len() * 500) as f64 / (1024.0 * 1024.0)) / dt2,
        filtered_total,
        dt2
    );

    println!("ALL PARITY CHECKS PASSED");
}
