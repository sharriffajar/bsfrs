//! Clean-room, zero-dependency pure-Rust Bitstream Filter engine (`bsfrs-core`).
//!
//! Supported filters:
//! - H.264: `mp4toannexb` (AVCC -> Annex-B), `annexbtomp4` (Annex-B -> AVCC + `avcC`), NAL inspector
//! - HEVC: `mp4toannexb` (HVCC -> Annex-B), NAL inspector
//! - AAC: `adtstoasc` (ADTS -> AudioSpecificConfig), `asctoadts` (ASC -> ADTS)
//! - AV1: OBU header parser and unit filter
//! - Unit filtering (`keep` / `drop`) for H.264, HEVC, and AV1

#![forbid(unsafe_code)]

pub mod aac;
pub mod av1;
pub mod error;
pub mod filter;
pub mod h264;
pub mod hevc;

pub use aac::{
    aac_adtstoasc, aac_adtstoasc_stream, aac_asctoadts, AdtsHeader, AudioSpecificConfig,
    MAX_ADTS_FRAME_LENGTH, SAMPLE_RATES,
};
pub use av1::{
    filter_av1_obus, inspect_av1_obus, parse_obu_header, read_leb128, ObuHeader, OBU_FRAME,
    OBU_FRAME_HEADER, OBU_METADATA, OBU_PADDING, OBU_REDUNDANT_FRAME_HEADER, OBU_SEQUENCE_HEADER,
    OBU_TEMPORAL_DELIMITER, OBU_TILE_GROUP, OBU_TILE_LIST,
};
pub use error::{BsfError, Result, MAX_EXTRADATA_SIZE, MAX_PACKET_SIZE, MAX_UNIT_COUNT};
pub use filter::{
    filter_h264_annexb, filter_h264_avcc, filter_hevc_annexb, filter_hevc_hvcc, nal_type_name_h264,
    nal_type_name_hevc, obu_type_name_av1, FilterMode,
};
pub use h264::{
    h264_annexb_to_avcc_packet, h264_annexb_to_mp4, h264_mp4toannexb_packet, inspect_h264_annexb,
    inspect_h264_avcc, iter_annexb_nals, AvcDecoderConfig, AvcHighProfileExt, H264Mp4ToAnnexB,
    H264NalInfo, START_CODE_3, START_CODE_4,
};
pub use hevc::{
    hevc_mp4toannexb_packet, inspect_hevc_annexb, inspect_hevc_hvcc, HevcDecoderConfig,
    HevcMp4ToAnnexB, HevcNalArray, HevcNalInfo,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_avcc(length_size: u8) -> Vec<u8> {
        let sps = vec![0x67, 0x64, 0x00, 0x1F, 0xAC, 0xD9];
        let pps = vec![0x68, 0xEE, 0x3C, 0x80];
        AvcDecoderConfig::from_param_sets(vec![sps], vec![pps], length_size)
            .unwrap()
            .to_bytes()
            .unwrap()
    }

    #[test]
    fn h264_mp4toannexb_length_sizes_1_2_4() {
        for length_size in [1u8, 2, 4] {
            let avcc = sample_avcc(length_size);
            let mut pkt = Vec::new();
            let idr = [0x65u8, 0x88, 0x84, 0x00];
            h264::write_nal_length(&mut pkt, idr.len(), length_size).unwrap();
            pkt.extend_from_slice(&idr);

            let out = h264_mp4toannexb_packet(&avcc, &pkt).unwrap();
            let nals = inspect_h264_annexb(&out);
            assert_eq!(nals.len(), 3, "length_size={length_size}");
            assert_eq!(nals[0].nal_unit_type, h264::NAL_SPS);
            assert_eq!(nals[1].nal_unit_type, h264::NAL_PPS);
            assert_eq!(nals[2].nal_unit_type, h264::NAL_IDR_SLICE);
            assert!(nals[2].is_idr);
        }
    }

    #[test]
    fn h264_mp4toannexb_aud_before_idr() {
        let avcc = sample_avcc(4);
        let aud = [0x09u8, 0xF0];
        let idr = [0x65u8, 0x88, 0x84];
        let mut pkt = Vec::new();
        h264::write_nal_length(&mut pkt, aud.len(), 4).unwrap();
        pkt.extend_from_slice(&aud);
        h264::write_nal_length(&mut pkt, idr.len(), 4).unwrap();
        pkt.extend_from_slice(&idr);

        let out = h264_mp4toannexb_packet(&avcc, &pkt).unwrap();
        let types: Vec<u8> = inspect_h264_annexb(&out)
            .into_iter()
            .map(|n| n.nal_unit_type)
            .collect();
        assert_eq!(types, vec![9, 7, 8, 5]);
    }

    #[test]
    fn h264_mp4toannexb_multiple_sps_pps() {
        let sps1 = vec![0x67, 0x42, 0x00, 0x1E, 0xAA];
        let sps2 = vec![0x67, 0x42, 0x00, 0x1E, 0xBB];
        let pps1 = vec![0x68, 0xCE, 0x38, 0x80];
        let pps2 = vec![0x68, 0xCE, 0x38, 0x81];
        let cfg = AvcDecoderConfig::from_param_sets(vec![sps1, sps2], vec![pps1, pps2], 4)
            .unwrap()
            .to_bytes()
            .unwrap();
        let mut pkt = Vec::new();
        let idr = [0x65u8, 0x88];
        h264::write_nal_length(&mut pkt, idr.len(), 4).unwrap();
        pkt.extend_from_slice(&idr);

        let out = h264_mp4toannexb_packet(&cfg, &pkt).unwrap();
        let types: Vec<u8> = inspect_h264_annexb(&out)
            .into_iter()
            .map(|n| n.nal_unit_type)
            .collect();
        assert_eq!(types, vec![7, 7, 8, 8, 5]);
    }

    #[test]
    fn h264_roundtrip_annexb_mp4_annexb() {
        let mut annexb = Vec::new();
        for nal in [
            &[0x67u8, 0x64, 0x00, 0x1F, 0xAC][..],
            &[0x68u8, 0xEE, 0x3C, 0x80][..],
            &[0x65u8, 0x88, 0x84, 0x21][..],
        ] {
            annexb.extend_from_slice(&START_CODE_4);
            annexb.extend_from_slice(nal);
        }
        let (avcc, mp4_pkts) = h264_annexb_to_mp4(&annexb, 4).unwrap();
        let back = h264_mp4toannexb_packet(&avcc, &mp4_pkts).unwrap();
        assert_eq!(back, annexb);
    }

    #[test]
    fn hevc_mp4toannexb_injects_vps_sps_pps_before_irap() {
        let mut hvcc = vec![1u8; 22];
        hvcc[21] = 0xFF; // lengthSizeMinusOne = 3 -> 4 bytes
        hvcc.push(3); // 3 arrays
        for (nal_type, payload) in [
            (hevc::NAL_VPS, &[0x40u8, 0x01, 0x0C][..]),
            (hevc::NAL_SPS, &[0x42u8, 0x01, 0x01][..]),
            (hevc::NAL_PPS, &[0x44u8, 0x01, 0xC1][..]),
        ] {
            hvcc.push(0x80 | nal_type);
            hvcc.extend_from_slice(&1u16.to_be_bytes());
            hvcc.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            hvcc.extend_from_slice(payload);
        }
        let idr = [0x26u8, 0x01, 0xAF, 0x06]; // IDR_W_RADL (type 19)
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&(idr.len() as u32).to_be_bytes());
        pkt.extend_from_slice(&idr);

        let out = hevc_mp4toannexb_packet(&hvcc, &pkt).unwrap();
        let types: Vec<u8> = inspect_hevc_annexb(&out)
            .into_iter()
            .map(|n| n.nal_unit_type)
            .collect();
        assert_eq!(types, vec![32, 33, 34, 19]);
    }

    #[test]
    fn aac_adts_asc_roundtrip() {
        let asc = [0x12u8, 0x10]; // AAC-LC, 44100 Hz, 2ch
        let raw = vec![0x21u8, 0x10, 0x05, 0x00, 0xA0];
        let adts = aac_asctoadts(&asc, &raw).unwrap();
        assert_eq!(adts.len(), 7 + raw.len());
        let (asc_out, raw_out) = aac_adtstoasc(&adts).unwrap();
        assert_eq!(asc_out, asc);
        assert_eq!(raw_out, raw);
    }

    #[test]
    fn aac_adtstoasc_with_crc_9byte_header() {
        let asc = [0x11u8, 0x90]; // AAC-LC, 48000 Hz, 2ch
        let raw = vec![0xDE, 0xAD, 0xBE, 0xEF];
        let mut adts = aac_asctoadts(&asc, &raw).unwrap();
        // Flip protection_absent to 0 (9-byte header) and bump frame_length by 2.
        adts[1] &= !0x01;
        let new_len = (9 + raw.len()) as u16;
        adts[3] = (adts[3] & 0xFC) | ((new_len >> 11) as u8 & 0x03);
        adts[4] = ((new_len >> 3) & 0xFF) as u8;
        adts[5] = ((new_len & 0x07) as u8) << 5 | (adts[5] & 0x1F);
        adts.insert(7, 0xAA);
        adts.insert(8, 0xBB);

        let (asc_out, raw_out) = aac_adtstoasc(&adts).unwrap();
        assert_eq!(asc_out, asc);
        assert_eq!(raw_out, raw);
    }

    #[test]
    fn filter_units_h264_and_av1() {
        let mut annexb = Vec::new();
        for nal in [
            &[0x09u8, 0xF0][..], // AUD
            &[0x06u8, 0x05][..], // SEI
            &[0x65u8, 0x88][..], // IDR
        ] {
            annexb.extend_from_slice(&START_CODE_4);
            annexb.extend_from_slice(nal);
        }
        let filtered = filter_h264_annexb(&annexb, FilterMode::Drop, &[6, 9]);
        let types: Vec<u8> = inspect_h264_annexb(&filtered)
            .into_iter()
            .map(|n| n.nal_unit_type)
            .collect();
        assert_eq!(types, vec![5]);

        // AV1: TD (type 2, size 0) + Sequence Header (type 1, size 2) + Padding (type 15, size 1)
        let obus = [
            0x12u8, 0x00, // TD
            0x0Au8, 0x02, 0xAA, 0xBB, // SH
            0x7Au8, 0x01, 0x00, // Padding
        ];
        let parsed = inspect_av1_obus(&obus).unwrap();
        assert_eq!(parsed.len(), 3);
        let kept = filter_av1_obus(
            &obus,
            FilterMode::Drop,
            &[OBU_TEMPORAL_DELIMITER, OBU_PADDING],
        )
        .unwrap();
        assert_eq!(kept, &[0x0Au8, 0x02, 0xAA, 0xBB]);
    }

    #[test]
    fn fuzz_malformed_inputs_25000_iterations() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        let mut buf = Vec::with_capacity(256);
        let mut extra = Vec::with_capacity(128);
        for _ in 0..25_000 {
            let blen = (next_u64() % 200) as usize;
            let elen = (next_u64() % 96) as usize;
            buf.clear();
            extra.clear();
            for _ in 0..blen {
                buf.push(next_u64() as u8);
            }
            for _ in 0..elen {
                extra.push(next_u64() as u8);
            }
            let len_size = match next_u64() % 4 {
                0 => 1,
                1 => 2,
                2 => 4,
                _ => 3,
            };

            let _ = h264_mp4toannexb_packet(&extra, &buf);
            let _ = h264_annexb_to_mp4(&buf, len_size);
            let _ = inspect_h264_annexb(&buf);
            let _ = inspect_h264_avcc(&buf, len_size);
            let _ = hevc_mp4toannexb_packet(&extra, &buf);
            let _ = inspect_hevc_annexb(&buf);
            let _ = inspect_hevc_hvcc(&buf, len_size);
            let _ = aac_adtstoasc(&buf);
            let _ = aac_adtstoasc_stream(&buf);
            let _ = aac_asctoadts(&extra, &buf);
            let _ = inspect_av1_obus(&buf);
            let _ = filter_av1_obus(&buf, FilterMode::Drop, &[OBU_PADDING]);
            let _ = filter_h264_avcc(&buf, len_size, FilterMode::Drop, &[6, 9]);
            let _ = filter_hevc_hvcc(&buf, len_size, FilterMode::Keep, &[32, 33, 34]);
        }
    }
}
