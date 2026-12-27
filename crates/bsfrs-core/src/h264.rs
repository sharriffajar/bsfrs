//! H.264 (AVC) Annex-B and AVCC bitstream filtering.

use crate::error::{BsfError, Result, MAX_EXTRADATA_SIZE, MAX_PACKET_SIZE, MAX_UNIT_COUNT};

/// 4-byte Annex-B start code prefix.
pub const START_CODE_4: [u8; 4] = [0x00, 0x00, 0x00, 0x01];
/// 3-byte Annex-B start code prefix.
pub const START_CODE_3: [u8; 3] = [0x00, 0x00, 0x01];

/// Non-IDR coded slice.
pub const NAL_SLICE: u8 = 1;
/// Coded slice data partition A.
pub const NAL_DPA: u8 = 2;
/// Coded slice data partition B.
pub const NAL_DPB: u8 = 3;
/// Coded slice data partition C.
pub const NAL_DPC: u8 = 4;
/// IDR coded slice (keyframe).
pub const NAL_IDR_SLICE: u8 = 5;
/// Supplemental Enhancement Information.
pub const NAL_SEI: u8 = 6;
/// Sequence Parameter Set.
pub const NAL_SPS: u8 = 7;
/// Picture Parameter Set.
pub const NAL_PPS: u8 = 8;
/// Access Unit Delimiter.
pub const NAL_AUD: u8 = 9;
/// End of sequence.
pub const NAL_END_SEQUENCE: u8 = 10;
/// End of stream.
pub const NAL_END_STREAM: u8 = 11;
/// Filler data.
pub const NAL_FILLER_DATA: u8 = 12;
/// SPS extension.
pub const NAL_SPS_EXT: u8 = 13;
/// Prefix NAL unit.
pub const NAL_PREFIX: u8 = 14;
/// Subset SPS.
pub const NAL_SUB_SPS: u8 = 15;

/// Metadata for a single H.264 NAL unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H264NalInfo {
    /// 5-bit NAL unit type (`header & 0x1F`).
    pub nal_unit_type: u8,
    /// 2-bit `nal_ref_idc` (`(header >> 5) & 0x03`).
    pub nal_ref_idc: u8,
    /// Byte offset of the NAL payload (first header byte) within the input buffer.
    pub offset: usize,
    /// Byte length of the NAL payload including its 1-byte header.
    pub len: usize,
    /// True for VCL slice NAL units (types 1..=5).
    pub is_vcl: bool,
    /// True for IDR slice NAL units (type 5).
    pub is_idr: bool,
}

/// Parsed ISO/IEC 14496-15 `AVCDecoderConfigurationRecord` (`avcC`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcDecoderConfig {
    /// Must be 1.
    pub configuration_version: u8,
    /// `AVCProfileIndication`.
    pub profile_indication: u8,
    /// `profile_compatibility`.
    pub profile_compatibility: u8,
    /// `AVCLevelIndication`.
    pub level_indication: u8,
    /// NAL length prefix size in bytes (1, 2, or 4).
    pub length_size: u8,
    /// Sequence Parameter Sets.
    pub sps: Vec<Vec<u8>>,
    /// Picture Parameter Sets.
    pub pps: Vec<Vec<u8>>,
    /// Optional high-profile extension fields (`chroma_format`, `bit_depth_luma_minus8`,
    /// `bit_depth_chroma_minus8`) and SPS extension NAL units.
    pub high_profile_ext: Option<AvcHighProfileExt>,
}

/// Trailing extension fields present in `avcC` for high profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcHighProfileExt {
    pub chroma_format: u8,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub sps_ext: Vec<Vec<u8>>,
}

impl AvcDecoderConfig {
    /// Parses an `avcC` extradata buffer.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() > MAX_EXTRADATA_SIZE {
            return Err(BsfError::SizeLimitExceeded);
        }
        if data.len() < 7 {
            return Err(BsfError::Truncated("avcC header shorter than 7 bytes"));
        }
        let configuration_version = data[0];
        if configuration_version != 1 {
            return Err(BsfError::InvalidData("avcC configurationVersion must be 1"));
        }
        let profile_indication = data[1];
        let profile_compatibility = data[2];
        let level_indication = data[3];
        let length_size_minus_one = data[4] & 0x03;
        let length_size = match length_size_minus_one {
            0 => 1,
            1 => 2,
            3 => 4,
            other => return Err(BsfError::InvalidLengthSize(other.saturating_add(1))),
        };

        let num_sps = (data[5] & 0x1F) as usize;
        let mut pos = 6usize;
        let mut sps = Vec::with_capacity(num_sps.min(16));
        for _ in 0..num_sps {
            let nal_len = read_be_u16(data, &mut pos, "avcC SPS length")? as usize;
            if nal_len == 0 {
                return Err(BsfError::InvalidData("avcC contains empty SPS"));
            }
            let end = pos
                .checked_add(nal_len)
                .ok_or(BsfError::SizeLimitExceeded)?;
            if end > data.len() {
                return Err(BsfError::Truncated("avcC SPS truncated"));
            }
            sps.push(data[pos..end].to_vec());
            pos = end;
        }

        if pos >= data.len() {
            return Err(BsfError::Truncated(
                "avcC missing numOfPictureParameterSets",
            ));
        }
        let num_pps = data[pos] as usize;
        pos += 1;
        let mut pps = Vec::with_capacity(num_pps.min(16));
        for _ in 0..num_pps {
            let nal_len = read_be_u16(data, &mut pos, "avcC PPS length")? as usize;
            if nal_len == 0 {
                return Err(BsfError::InvalidData("avcC contains empty PPS"));
            }
            let end = pos
                .checked_add(nal_len)
                .ok_or(BsfError::SizeLimitExceeded)?;
            if end > data.len() {
                return Err(BsfError::Truncated("avcC PPS truncated"));
            }
            pps.push(data[pos..end].to_vec());
            pos = end;
        }

        let is_high = matches!(profile_indication, 100 | 110 | 122 | 144);
        let high_profile_ext = if is_high && pos.saturating_add(4) <= data.len() {
            let chroma_format = data[pos] & 0x03;
            let bit_depth_luma_minus8 = data[pos + 1] & 0x07;
            let bit_depth_chroma_minus8 = data[pos + 2] & 0x07;
            let num_sps_ext = data[pos + 3] as usize;
            pos += 4;
            let mut sps_ext = Vec::with_capacity(num_sps_ext.min(8));
            for _ in 0..num_sps_ext {
                let nal_len = read_be_u16(data, &mut pos, "avcC SPS ext length")? as usize;
                let end = pos
                    .checked_add(nal_len)
                    .ok_or(BsfError::SizeLimitExceeded)?;
                if end > data.len() {
                    return Err(BsfError::Truncated("avcC SPS ext truncated"));
                }
                sps_ext.push(data[pos..end].to_vec());
                pos = end;
            }
            Some(AvcHighProfileExt {
                chroma_format,
                bit_depth_luma_minus8,
                bit_depth_chroma_minus8,
                sps_ext,
            })
        } else {
            None
        };

        Ok(Self {
            configuration_version,
            profile_indication,
            profile_compatibility,
            level_indication,
            length_size,
            sps,
            pps,
            high_profile_ext,
        })
    }

    /// Serializes this record back to `avcC` bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.configuration_version != 1 {
            return Err(BsfError::InvalidData("avcC configurationVersion must be 1"));
        }
        let length_size_minus_one = match self.length_size {
            1 => 0u8,
            2 => 1u8,
            4 => 3u8,
            other => return Err(BsfError::InvalidLengthSize(other)),
        };
        if self.sps.len() > 31 {
            return Err(BsfError::InvalidData("avcC supports at most 31 SPS units"));
        }
        if self.pps.len() > 255 {
            return Err(BsfError::InvalidData("avcC supports at most 255 PPS units"));
        }

        let mut total = 7usize;
        for unit in self.sps.iter().chain(self.pps.iter()) {
            if unit.is_empty() || unit.len() > u16::MAX as usize {
                return Err(BsfError::InvalidData(
                    "avcC parameter set length out of range",
                ));
            }
            total = total
                .checked_add(2 + unit.len())
                .ok_or(BsfError::SizeLimitExceeded)?;
        }
        if total > MAX_EXTRADATA_SIZE {
            return Err(BsfError::SizeLimitExceeded);
        }
        if let Some(ext) = &self.high_profile_ext {
            if ext.sps_ext.len() > 255 {
                return Err(BsfError::InvalidData(
                    "avcC supports at most 255 SPS ext units",
                ));
            }
            total = total.checked_add(4).ok_or(BsfError::SizeLimitExceeded)?;
            for unit in &ext.sps_ext {
                if unit.len() > u16::MAX as usize {
                    return Err(BsfError::InvalidData("avcC SPS ext length out of range"));
                }
                total = total
                    .checked_add(2 + unit.len())
                    .ok_or(BsfError::SizeLimitExceeded)?;
            }
            if total > MAX_EXTRADATA_SIZE {
                return Err(BsfError::SizeLimitExceeded);
            }
        }

        let mut out = Vec::with_capacity(total);
        out.push(1);
        out.push(self.profile_indication);
        out.push(self.profile_compatibility);
        out.push(self.level_indication);
        out.push(0xFC | length_size_minus_one);
        out.push(0xE0 | (self.sps.len() as u8));
        for unit in &self.sps {
            out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
        out.push(self.pps.len() as u8);
        for unit in &self.pps {
            out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
        if let Some(ext) = &self.high_profile_ext {
            out.push(0xFC | (ext.chroma_format & 0x03));
            out.push(0xF8 | (ext.bit_depth_luma_minus8 & 0x07));
            out.push(0xF8 | (ext.bit_depth_chroma_minus8 & 0x07));
            out.push(ext.sps_ext.len() as u8);
            for unit in &ext.sps_ext {
                out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
                out.extend_from_slice(unit);
            }
        }
        Ok(out)
    }

    /// Formats all SPS and PPS units with 4-byte Annex-B start codes.
    pub fn to_annexb_param_sets(&self) -> Vec<u8> {
        let cap: usize = self
            .sps
            .iter()
            .chain(self.pps.iter())
            .map(|u| 4 + u.len())
            .sum();
        let mut out = Vec::with_capacity(cap);
        for sps in &self.sps {
            out.extend_from_slice(&START_CODE_4);
            out.extend_from_slice(sps);
        }
        for pps in &self.pps {
            out.extend_from_slice(&START_CODE_4);
            out.extend_from_slice(pps);
        }
        out
    }

    /// Builds an `AvcDecoderConfig` from SPS/PPS slices and an optional SPS_EXT list.
    pub fn from_param_sets(sps: Vec<Vec<u8>>, pps: Vec<Vec<u8>>, length_size: u8) -> Result<Self> {
        if !matches!(length_size, 1 | 2 | 4) {
            return Err(BsfError::InvalidLengthSize(length_size));
        }
        let first_sps = sps.first().ok_or(BsfError::InvalidData(
            "at least one SPS is required to build avcC",
        ))?;
        if first_sps.len() < 4 {
            return Err(BsfError::Truncated("SPS shorter than 4 bytes"));
        }
        Ok(Self {
            configuration_version: 1,
            profile_indication: first_sps[1],
            profile_compatibility: first_sps[2],
            level_indication: first_sps[3],
            length_size,
            sps,
            pps,
            high_profile_ext: None,
        })
    }
}

/// Stateful H.264 `mp4toannexb` bitstream filter.
#[derive(Debug, Clone)]
pub struct H264Mp4ToAnnexB {
    config: AvcDecoderConfig,
    param_sets_annexb: Vec<u8>,
    new_idr: bool,
    sps_seen: bool,
    pps_seen: bool,
}

impl H264Mp4ToAnnexB {
    /// Creates a new filter from raw `avcC` extradata.
    pub fn new(extradata: &[u8]) -> Result<Self> {
        let config = AvcDecoderConfig::parse(extradata)?;
        Ok(Self::from_config(config))
    }

    /// Creates a new filter from a parsed [`AvcDecoderConfig`].
    pub fn from_config(config: AvcDecoderConfig) -> Self {
        let param_sets_annexb = config.to_annexb_param_sets();
        Self {
            config,
            param_sets_annexb,
            new_idr: true,
            sps_seen: false,
            pps_seen: false,
        }
    }

    /// Returns the parsed `avcC` configuration.
    pub fn config(&self) -> &AvcDecoderConfig {
        &self.config
    }

    /// Resets IDR/SPS/PPS tracking state (e.g. after a seek).
    pub fn reset(&mut self) {
        self.new_idr = true;
        self.sps_seen = false;
        self.pps_seen = false;
    }

    /// Converts a single AVCC length-prefixed packet to Annex-B format.
    pub fn filter_packet(&mut self, packet: &[u8]) -> Result<Vec<u8>> {
        if packet.len() > MAX_PACKET_SIZE {
            return Err(BsfError::SizeLimitExceeded);
        }
        let len_size = self.config.length_size as usize;
        let mut pos = 0usize;
        let mut unit_count = 0usize;
        let mut out = Vec::with_capacity(
            packet
                .len()
                .saturating_add(self.param_sets_annexb.len())
                .saturating_add(16),
        );

        let mut pending_param_injection = false;

        while pos < packet.len() {
            let nal_len = read_nal_length(packet, &mut pos, len_size)?;
            if nal_len == 0 {
                continue;
            }
            unit_count += 1;
            if unit_count > MAX_UNIT_COUNT {
                return Err(BsfError::SizeLimitExceeded);
            }
            let end = pos
                .checked_add(nal_len)
                .ok_or(BsfError::SizeLimitExceeded)?;
            if end > packet.len() {
                return Err(BsfError::Truncated("AVCC NAL unit exceeds packet boundary"));
            }
            let nal = &packet[pos..end];
            pos = end;

            let nal_type = nal[0] & 0x1F;
            let mut inject_before_nal = false;
            match nal_type {
                NAL_SPS => {
                    self.sps_seen = true;
                    pending_param_injection = false;
                }
                NAL_PPS => {
                    self.pps_seen = true;
                    pending_param_injection = false;
                }
                NAL_AUD => {
                    if self.new_idr && !self.sps_seen && !self.pps_seen {
                        pending_param_injection = true;
                    }
                }
                NAL_IDR_SLICE => {
                    if (self.new_idr && !self.sps_seen && !self.pps_seen) || pending_param_injection
                    {
                        inject_before_nal = true;
                        pending_param_injection = false;
                    }
                    self.new_idr = false;
                    self.sps_seen = false;
                    self.pps_seen = false;
                }
                NAL_SLICE | NAL_DPA | NAL_DPB | NAL_DPC => {
                    pending_param_injection = false;
                    self.new_idr = true;
                    self.sps_seen = false;
                    self.pps_seen = false;
                }
                _ => {
                    // Keep pending_param_injection intact across SEI/prefix/filler so
                    // parameter sets are only injected if an IDR slice follows.
                }
            }

            let extra_len = if inject_before_nal {
                self.param_sets_annexb.len()
            } else {
                0
            };
            if out
                .len()
                .checked_add(extra_len)
                .and_then(|n| n.checked_add(4 + nal.len()))
                .map_or(true, |n| n > MAX_PACKET_SIZE)
            {
                return Err(BsfError::SizeLimitExceeded);
            }
            if inject_before_nal {
                out.extend_from_slice(&self.param_sets_annexb);
            }
            out.extend_from_slice(&START_CODE_4);
            out.extend_from_slice(nal);
        }

        Ok(out)
    }
}

/// Stateless helper converting one AVCC packet to Annex-B using `avcC` extradata.
pub fn h264_mp4toannexb_packet(extradata: &[u8], packet: &[u8]) -> Result<Vec<u8>> {
    let mut filter = H264Mp4ToAnnexB::new(extradata)?;
    filter.filter_packet(packet)
}

/// Converts an H.264 Annex-B byte stream into `(avcC_extradata, avcc_packets)`.
pub fn h264_annexb_to_mp4(stream: &[u8], length_size: u8) -> Result<(Vec<u8>, Vec<u8>)> {
    if stream.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(BsfError::InvalidLengthSize(length_size));
    }

    let mut sps_list = Vec::new();
    let mut pps_list = Vec::new();
    let mut out = Vec::with_capacity(stream.len());
    let mut unit_count = 0usize;

    for nal in iter_annexb_nals(stream) {
        if nal.is_empty() {
            continue;
        }
        unit_count += 1;
        if unit_count > MAX_UNIT_COUNT {
            return Err(BsfError::SizeLimitExceeded);
        }
        let nal_type = nal[0] & 0x1F;
        match nal_type {
            NAL_SPS
                if !sps_list
                    .iter()
                    .any(|existing: &Vec<u8>| existing.as_slice() == nal) =>
            {
                sps_list.push(nal.to_vec());
            }
            NAL_PPS
                if !pps_list
                    .iter()
                    .any(|existing: &Vec<u8>| existing.as_slice() == nal) =>
            {
                pps_list.push(nal.to_vec());
            }
            _ => {}
        }
        write_nal_length(&mut out, nal.len(), length_size)?;
        out.extend_from_slice(nal);
    }

    let avcc = AvcDecoderConfig::from_param_sets(sps_list, pps_list, length_size)?.to_bytes()?;
    Ok((avcc, out))
}

/// Converts a single H.264 Annex-B packet to length-prefixed AVCC bytes.
pub fn h264_annexb_to_avcc_packet(
    packet: &[u8],
    length_size: u8,
    strip_param_sets: bool,
) -> Result<Vec<u8>> {
    if packet.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(BsfError::InvalidLengthSize(length_size));
    }
    let mut out = Vec::with_capacity(packet.len());
    let mut unit_count = 0usize;
    for nal in iter_annexb_nals(packet) {
        if nal.is_empty() {
            continue;
        }
        unit_count += 1;
        if unit_count > MAX_UNIT_COUNT {
            return Err(BsfError::SizeLimitExceeded);
        }
        let nal_type = nal[0] & 0x1F;
        if strip_param_sets && matches!(nal_type, NAL_SPS | NAL_PPS) {
            continue;
        }
        write_nal_length(&mut out, nal.len(), length_size)?;
        out.extend_from_slice(nal);
    }
    Ok(out)
}

/// Returns an iterator over raw NAL unit slices (without start codes) in an Annex-B stream.
pub fn iter_annexb_nals(data: &[u8]) -> AnnexBNalIter<'_> {
    AnnexBNalIter {
        data,
        next_start: find_start_code(data, 0),
    }
}

/// Zero-copy iterator over Annex-B NAL units.
pub struct AnnexBNalIter<'a> {
    data: &'a [u8],
    next_start: Option<(usize, usize)>,
}

impl<'a> Iterator for AnnexBNalIter<'a> {
    type Item = &'a [u8];

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (start_pos, start_len) = self.next_start?;
        let nal_start = start_pos + start_len;
        let next = find_start_code(self.data, nal_start);
        self.next_start = next;
        let nal_end = match next {
            Some((next_pos, _)) => next_pos,
            None => {
                // Trim trailing zero padding bytes at EOF.
                let mut trimmed = self.data.len();
                while trimmed > nal_start && self.data[trimmed - 1] == 0x00 {
                    trimmed -= 1;
                }
                trimmed
            }
        };
        Some(&self.data[nal_start..nal_end])
    }
}

/// Inspects all H.264 NAL units in an Annex-B buffer.
pub fn inspect_h264_annexb(data: &[u8]) -> Vec<H264NalInfo> {
    let base = data.as_ptr() as usize;
    let mut out = Vec::new();
    for nal in iter_annexb_nals(data) {
        if nal.is_empty() {
            continue;
        }
        let header = nal[0];
        let nal_unit_type = header & 0x1F;
        let nal_ref_idc = (header >> 5) & 0x03;
        out.push(H264NalInfo {
            nal_unit_type,
            nal_ref_idc,
            offset: nal.as_ptr() as usize - base,
            len: nal.len(),
            is_vcl: (1..=5).contains(&nal_unit_type),
            is_idr: nal_unit_type == NAL_IDR_SLICE,
        });
        if out.len() >= MAX_UNIT_COUNT {
            break;
        }
    }
    out
}

/// Inspects all H.264 NAL units in an AVCC length-prefixed buffer.
pub fn inspect_h264_avcc(data: &[u8], length_size: u8) -> Result<Vec<H264NalInfo>> {
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(BsfError::InvalidLengthSize(length_size));
    }
    if data.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < data.len() {
        let nal_len = read_nal_length(data, &mut pos, length_size as usize)?;
        if nal_len == 0 {
            continue;
        }
        let end = pos
            .checked_add(nal_len)
            .ok_or(BsfError::SizeLimitExceeded)?;
        if end > data.len() {
            return Err(BsfError::Truncated("AVCC NAL unit exceeds buffer boundary"));
        }
        let header = data[pos];
        let nal_unit_type = header & 0x1F;
        let nal_ref_idc = (header >> 5) & 0x03;
        out.push(H264NalInfo {
            nal_unit_type,
            nal_ref_idc,
            offset: pos,
            len: nal_len,
            is_vcl: (1..=5).contains(&nal_unit_type),
            is_idr: nal_unit_type == NAL_IDR_SLICE,
        });
        pos = end;
        if out.len() >= MAX_UNIT_COUNT {
            return Err(BsfError::SizeLimitExceeded);
        }
    }
    Ok(out)
}

#[inline]
pub(crate) fn find_start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let len = data.len();
    let mut i = from;
    // Boyer-Moore-style 3-byte skip on data[i + 2].
    // Any Annex-B start code (00 00 01 or 00 00 00 01) requires data[i + 2] <= 1.
    while i + 2 < len {
        let b2 = data[i + 2];
        if b2 > 1 {
            i += 3;
        } else if b2 == 1 {
            if data[i] == 0x00 && data[i + 1] == 0x00 {
                return Some((i, 3));
            }
            i += 3;
        } else {
            if data[i] == 0x00 && data[i + 1] == 0x00 && i + 3 < len && data[i + 3] == 0x01 {
                return Some((i, 4));
            }
            i += if data[i + 1] == 0x00 { 1 } else { 2 };
        }
    }
    None
}

pub(crate) fn read_be_u16(data: &[u8], pos: &mut usize, ctx: &'static str) -> Result<u16> {
    let end = pos.checked_add(2).ok_or(BsfError::SizeLimitExceeded)?;
    if end > data.len() {
        return Err(BsfError::Truncated(ctx));
    }
    let val = u16::from_be_bytes([data[*pos], data[*pos + 1]]);
    *pos = end;
    Ok(val)
}

pub(crate) fn read_nal_length(data: &[u8], pos: &mut usize, len_size: usize) -> Result<usize> {
    let end = pos
        .checked_add(len_size)
        .ok_or(BsfError::SizeLimitExceeded)?;
    if end > data.len() {
        return Err(BsfError::Truncated("NAL length prefix truncated"));
    }
    let val = match len_size {
        1 => data[*pos] as usize,
        2 => u16::from_be_bytes([data[*pos], data[*pos + 1]]) as usize,
        4 => u32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]])
            as usize,
        other => return Err(BsfError::InvalidLengthSize(other as u8)),
    };
    *pos = end;
    Ok(val)
}

pub(crate) fn write_nal_length(out: &mut Vec<u8>, len: usize, len_size: u8) -> Result<()> {
    match len_size {
        1 => {
            if len > u8::MAX as usize {
                return Err(BsfError::InvalidData(
                    "NAL unit exceeds 1-byte length prefix",
                ));
            }
            out.push(len as u8);
        }
        2 => {
            if len > u16::MAX as usize {
                return Err(BsfError::InvalidData(
                    "NAL unit exceeds 2-byte length prefix",
                ));
            }
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        4 => {
            if len > u32::MAX as usize {
                return Err(BsfError::SizeLimitExceeded);
            }
            out.extend_from_slice(&(len as u32).to_be_bytes());
        }
        other => return Err(BsfError::InvalidLengthSize(other)),
    }
    Ok(())
}
