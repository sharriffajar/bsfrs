//! NAL unit filtering and human-readable type names for H.264, HEVC, and AV1.

use crate::av1::{
    OBU_FRAME, OBU_FRAME_HEADER, OBU_METADATA, OBU_PADDING, OBU_REDUNDANT_FRAME_HEADER,
    OBU_SEQUENCE_HEADER, OBU_TEMPORAL_DELIMITER, OBU_TILE_GROUP, OBU_TILE_LIST,
};
use crate::error::{BsfError, Result, MAX_PACKET_SIZE, MAX_UNIT_COUNT};
use crate::h264::{iter_annexb_nals, read_nal_length, write_nal_length, START_CODE_4};

/// Filter mode for unit filtering (`keep` or `drop`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMode {
    /// Keep only units whose type is in the target list.
    Keep,
    /// Drop units whose type is in the target list.
    Drop,
}

/// Filters H.264 Annex-B NAL units by type.
pub fn filter_h264_annexb(data: &[u8], mode: FilterMode, nal_types: &[u8]) -> Vec<u8> {
    let mut mask = 0u32;
    for &t in nal_types {
        if t < 32 {
            mask |= 1u32 << t;
        }
    }
    let mut out = Vec::with_capacity(data.len());
    for nal in iter_annexb_nals(data) {
        if nal.is_empty() {
            continue;
        }
        let nal_type = nal[0] & 0x1F;
        let matched = (mask & (1u32 << nal_type)) != 0;
        let keep = match mode {
            FilterMode::Keep => matched,
            FilterMode::Drop => !matched,
        };
        if keep {
            out.extend_from_slice(&START_CODE_4);
            out.extend_from_slice(nal);
        }
    }
    out
}

/// Filters H.264 AVCC length-prefixed NAL units by type.
pub fn filter_h264_avcc(
    data: &[u8],
    length_size: u8,
    mode: FilterMode,
    nal_types: &[u8],
) -> Result<Vec<u8>> {
    filter_length_prefixed(data, length_size, mode, nal_types, |nal| nal[0] & 0x1F)
}

/// Filters HEVC Annex-B NAL units by type.
pub fn filter_hevc_annexb(data: &[u8], mode: FilterMode, nal_types: &[u8]) -> Vec<u8> {
    let mut mask = 0u64;
    for &t in nal_types {
        if t < 64 {
            mask |= 1u64 << t;
        }
    }
    let mut out = Vec::with_capacity(data.len());
    for nal in iter_annexb_nals(data) {
        if nal.len() < 2 {
            continue;
        }
        let nal_type = (nal[0] >> 1) & 0x3F;
        let matched = (mask & (1u64 << nal_type)) != 0;
        let keep = match mode {
            FilterMode::Keep => matched,
            FilterMode::Drop => !matched,
        };
        if keep {
            out.extend_from_slice(&START_CODE_4);
            out.extend_from_slice(nal);
        }
    }
    out
}

/// Filters HEVC HVCC length-prefixed NAL units by type.
pub fn filter_hevc_hvcc(
    data: &[u8],
    length_size: u8,
    mode: FilterMode,
    nal_types: &[u8],
) -> Result<Vec<u8>> {
    filter_length_prefixed(data, length_size, mode, nal_types, |nal| {
        (nal[0] >> 1) & 0x3F
    })
}

fn filter_length_prefixed<F>(
    data: &[u8],
    length_size: u8,
    mode: FilterMode,
    nal_types: &[u8],
    get_type: F,
) -> Result<Vec<u8>>
where
    F: Fn(&[u8]) -> u8,
{
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(BsfError::InvalidLengthSize(length_size));
    }
    if data.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    let mut pos = 0usize;
    let mut unit_count = 0usize;
    let mut out = Vec::with_capacity(data.len());
    while pos < data.len() {
        let nal_len = read_nal_length(data, &mut pos, length_size as usize)?;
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
        if end > data.len() {
            return Err(BsfError::Truncated("NAL unit exceeds buffer boundary"));
        }
        let nal = &data[pos..end];
        pos = end;
        if should_keep(get_type(nal), mode, nal_types) {
            write_nal_length(&mut out, nal.len(), length_size)?;
            out.extend_from_slice(nal);
        }
    }
    Ok(out)
}

#[inline]
fn should_keep(unit_type: u8, mode: FilterMode, targets: &[u8]) -> bool {
    let matched = targets.contains(&unit_type);
    match mode {
        FilterMode::Keep => matched,
        FilterMode::Drop => !matched,
    }
}

/// Returns a short spec name for an H.264 NAL unit type.
pub fn nal_type_name_h264(nal_type: u8) -> &'static str {
    match nal_type {
        1 => "SLICE",
        2 => "DPA",
        3 => "DPB",
        4 => "DPC",
        5 => "IDR",
        6 => "SEI",
        7 => "SPS",
        8 => "PPS",
        9 => "AUD",
        10 => "END_SEQ",
        11 => "END_STREAM",
        12 => "FILLER",
        13 => "SPS_EXT",
        14 => "PREFIX",
        15 => "SUB_SPS",
        _ => "OTHER",
    }
}

/// Returns a short spec name for an HEVC NAL unit type.
pub fn nal_type_name_hevc(nal_type: u8) -> &'static str {
    match nal_type {
        0 => "TRAIL_N",
        1 => "TRAIL_R",
        16 => "BLA_W_LP",
        17 => "BLA_W_RADL",
        18 => "BLA_N_LP",
        19 => "IDR_W_RADL",
        20 => "IDR_N_LP",
        21 => "CRA_NUT",
        32 => "VPS",
        33 => "SPS",
        34 => "PPS",
        35 => "AUD",
        36 => "EOS",
        37 => "EOB",
        38 => "FD",
        39 => "SEI_PREFIX",
        40 => "SEI_SUFFIX",
        _ => "OTHER",
    }
}

/// Returns a short spec name for an AV1 OBU type.
pub fn obu_type_name_av1(obu_type: u8) -> &'static str {
    match obu_type {
        OBU_SEQUENCE_HEADER => "SEQUENCE_HEADER",
        OBU_TEMPORAL_DELIMITER => "TEMPORAL_DELIMITER",
        OBU_FRAME_HEADER => "FRAME_HEADER",
        OBU_TILE_GROUP => "TILE_GROUP",
        OBU_METADATA => "METADATA",
        OBU_FRAME => "FRAME",
        OBU_REDUNDANT_FRAME_HEADER => "REDUNDANT_FRAME_HEADER",
        OBU_TILE_LIST => "TILE_LIST",
        OBU_PADDING => "PADDING",
        _ => "RESERVED",
    }
}
