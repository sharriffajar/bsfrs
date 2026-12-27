//! AV1 OBU header parser and unit filter.

use crate::error::{BsfError, Result, MAX_PACKET_SIZE, MAX_UNIT_COUNT};
use crate::filter::FilterMode;

/// AV1 Sequence Header OBU.
pub const OBU_SEQUENCE_HEADER: u8 = 1;
/// AV1 Temporal Delimiter OBU.
pub const OBU_TEMPORAL_DELIMITER: u8 = 2;
/// AV1 Frame Header OBU.
pub const OBU_FRAME_HEADER: u8 = 3;
/// AV1 Tile Group OBU.
pub const OBU_TILE_GROUP: u8 = 4;
/// AV1 Metadata OBU.
pub const OBU_METADATA: u8 = 5;
/// AV1 Frame OBU.
pub const OBU_FRAME: u8 = 6;
/// AV1 Redundant Frame Header OBU.
pub const OBU_REDUNDANT_FRAME_HEADER: u8 = 7;
/// AV1 Tile List OBU.
pub const OBU_TILE_LIST: u8 = 8;
/// AV1 Padding OBU.
pub const OBU_PADDING: u8 = 15;

/// Parsed AV1 OBU header and byte bounds within its containing buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObuHeader {
    pub obu_type: u8,
    pub extension_flag: bool,
    pub has_size_field: bool,
    pub temporal_id: u8,
    pub spatial_id: u8,
    /// Byte offset where this OBU begins.
    pub offset: usize,
    /// Header length including optional extension byte and LEB128 size field.
    pub header_len: usize,
    /// Payload size if `has_size_field` is true.
    pub payload_len: Option<usize>,
    /// Total byte length (`header_len + payload_len`).
    pub total_len: usize,
}

/// Reads an unsigned LEB128 integer (up to 8 bytes per AV1 spec).
pub fn read_leb128(data: &[u8]) -> Result<(u64, usize)> {
    let mut value = 0u64;
    for i in 0..8usize {
        if i >= data.len() {
            return Err(BsfError::Truncated("AV1 LEB128 truncated"));
        }
        let byte = data[i];
        value |= ((byte & 0x7F) as u64) << (i * 7);
        if (byte & 0x80) == 0 {
            if value > u32::MAX as u64 {
                return Err(BsfError::InvalidData("AV1 LEB128 exceeds u32::MAX"));
            }
            return Ok((value, i + 1));
        }
    }
    Err(BsfError::InvalidData("AV1 LEB128 exceeds 8 bytes"))
}

/// Parses a single AV1 OBU header starting at `data[offset..]`.
pub fn parse_obu_header(data: &[u8], offset: usize) -> Result<ObuHeader> {
    if offset >= data.len() {
        return Err(BsfError::Truncated("AV1 OBU header missing"));
    }
    let header_byte = data[offset];
    if (header_byte & 0x80) != 0 {
        return Err(BsfError::InvalidData("AV1 OBU forbidden bit must be 0"));
    }
    let obu_type = (header_byte >> 3) & 0x0F;
    let extension_flag = (header_byte & 0x04) != 0;
    let has_size_field = (header_byte & 0x02) != 0;

    let mut pos = offset + 1;
    let (temporal_id, spatial_id) = if extension_flag {
        if pos >= data.len() {
            return Err(BsfError::Truncated("AV1 OBU extension header missing"));
        }
        let ext = data[pos];
        pos += 1;
        ((ext >> 5) & 0x07, (ext >> 3) & 0x03)
    } else {
        (0, 0)
    };

    let (payload_len, total_len) = if has_size_field {
        let (size, leb_len) = read_leb128(&data[pos..])?;
        pos += leb_len;
        let payload_size = usize::try_from(size).map_err(|_| BsfError::SizeLimitExceeded)?;
        let header_len = pos - offset;
        let total = header_len
            .checked_add(payload_size)
            .ok_or(BsfError::SizeLimitExceeded)?;
        if offset
            .checked_add(total)
            .map_or(true, |end| end > data.len())
        {
            return Err(BsfError::Truncated("AV1 OBU payload exceeds buffer"));
        }
        (Some(payload_size), total)
    } else {
        let total = data.len() - offset;
        (None, total)
    };

    Ok(ObuHeader {
        obu_type,
        extension_flag,
        has_size_field,
        temporal_id,
        spatial_id,
        offset,
        header_len: pos - offset,
        payload_len,
        total_len,
    })
}

/// Inspects all OBUs in an AV1 low-overhead bitstream buffer.
pub fn inspect_av1_obus(data: &[u8]) -> Result<Vec<ObuHeader>> {
    if data.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < data.len() {
        let obu = parse_obu_header(data, pos)?;
        if obu.total_len == 0 {
            return Err(BsfError::InvalidData("AV1 OBU has zero total length"));
        }
        out.push(obu);
        pos += obu.total_len;
        if out.len() >= MAX_UNIT_COUNT {
            return Err(BsfError::SizeLimitExceeded);
        }
    }
    Ok(out)
}

/// Filters AV1 OBUs by keeping or dropping the specified `obu_type` values.
pub fn filter_av1_obus(data: &[u8], mode: FilterMode, types: &[u8]) -> Result<Vec<u8>> {
    let obus = inspect_av1_obus(data)?;
    let mut out = Vec::with_capacity(data.len());
    for obu in obus {
        let matched = types.contains(&obu.obu_type);
        let keep = match mode {
            FilterMode::Keep => matched,
            FilterMode::Drop => !matched,
        };
        if keep {
            out.extend_from_slice(&data[obu.offset..obu.offset + obu.total_len]);
        }
    }
    Ok(out)
}
