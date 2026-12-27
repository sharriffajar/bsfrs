//! AAC ADTS <-> AudioSpecificConfig (ASC) bitstream filtering.

use crate::error::{BsfError, Result, MAX_PACKET_SIZE, MAX_UNIT_COUNT};

/// Standard MPEG-4 Audio sampling frequency table (indices 0..=12).
pub const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

/// Maximum total ADTS frame length representable in 13 bits.
pub const MAX_ADTS_FRAME_LENGTH: usize = 0x1FFF;

/// Parsed 7-byte (or 9-byte with CRC) AAC ADTS header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdtsHeader {
    /// 0 for MPEG-4, 1 for MPEG-2.
    pub id: u8,
    /// Layer (always 0 in valid AAC ADTS).
    pub layer: u8,
    /// True if 7-byte header (no CRC); false if 9-byte header (2-byte CRC follows).
    pub protection_absent: bool,
    /// Audio Object Type (`profile + 1`, e.g. 2 for AAC-LC).
    pub object_type: u8,
    /// Sampling frequency index (0..=12).
    pub sampling_frequency_index: u8,
    /// Channel configuration (0..=7).
    pub channel_configuration: u8,
    /// Total frame length including header bytes.
    pub frame_length: u16,
    /// ADTS buffer fullness (11 bits, `0x7FF` indicates VBR).
    pub buffer_fullness: u16,
    /// Number of raw data blocks minus 1 (0 means 1 AAC frame).
    pub num_raw_data_blocks: u8,
}

impl AdtsHeader {
    /// Returns header length in bytes (7 without CRC, 9 with CRC).
    pub fn header_len(&self) -> usize {
        if self.protection_absent {
            7
        } else {
            9
        }
    }

    /// Parses an ADTS header from the start of `data`.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 7 {
            return Err(BsfError::Truncated("ADTS header shorter than 7 bytes"));
        }
        if data[0] != 0xFF || (data[1] & 0xF0) != 0xF0 {
            return Err(BsfError::InvalidData("missing ADTS 12-bit syncword 0xFFF"));
        }
        let id = (data[1] >> 3) & 0x01;
        let layer = (data[1] >> 1) & 0x03;
        if layer != 0 {
            return Err(BsfError::InvalidData("ADTS layer must be 0"));
        }
        let protection_absent = (data[1] & 0x01) != 0;
        let profile = (data[2] >> 6) & 0x03;
        let object_type = profile + 1;
        let sampling_frequency_index = (data[2] >> 2) & 0x0F;
        if sampling_frequency_index as usize >= SAMPLE_RATES.len() {
            return Err(BsfError::InvalidData(
                "ADTS sampling_frequency_index out of range",
            ));
        }
        let channel_configuration = ((data[2] & 0x01) << 2) | ((data[3] >> 6) & 0x03);
        let frame_length = (((data[3] & 0x03) as u16) << 11)
            | ((data[4] as u16) << 3)
            | (((data[5] >> 5) & 0x07) as u16);
        let buffer_fullness = (((data[5] & 0x1F) as u16) << 6) | (((data[6] >> 2) & 0x3F) as u16);
        let num_raw_data_blocks = data[6] & 0x03;

        let hdr_len = if protection_absent { 7 } else { 9 };
        if (frame_length as usize) < hdr_len {
            return Err(BsfError::InvalidData(
                "ADTS frame_length smaller than header",
            ));
        }
        if data.len() < hdr_len {
            return Err(BsfError::Truncated(
                "ADTS header with CRC shorter than 9 bytes",
            ));
        }

        Ok(Self {
            id,
            layer,
            protection_absent,
            object_type,
            sampling_frequency_index,
            channel_configuration,
            frame_length,
            buffer_fullness,
            num_raw_data_blocks,
        })
    }

    /// Encodes a 2-byte MPEG-4 `AudioSpecificConfig` from this ADTS header.
    pub fn to_asc(&self) -> [u8; 2] {
        let aot = self.object_type & 0x1F;
        let sr = self.sampling_frequency_index & 0x0F;
        let ch = self.channel_configuration & 0x0F;
        [(aot << 3) | (sr >> 1), ((sr & 0x01) << 7) | (ch << 3)]
    }

    /// Builds a 7-byte ADTS header (no CRC) from this descriptor.
    pub fn encode(&self) -> Result<[u8; 7]> {
        if !(1..=4).contains(&self.object_type) {
            return Err(BsfError::Unsupported(
                "ADTS only supports object types 1..=4",
            ));
        }
        if self.sampling_frequency_index as usize >= SAMPLE_RATES.len() {
            return Err(BsfError::InvalidData(
                "ADTS sampling_frequency_index out of range",
            ));
        }
        if self.channel_configuration > 7 {
            return Err(BsfError::InvalidData(
                "ADTS channel_configuration out of range",
            ));
        }
        if self.frame_length < 7 || self.frame_length as usize > MAX_ADTS_FRAME_LENGTH {
            return Err(BsfError::InvalidData("ADTS frame_length out of range"));
        }
        let profile = self.object_type - 1;
        let len = self.frame_length;
        let full = self.buffer_fullness & 0x7FF;
        Ok([
            0xFF,
            0xF0 | ((self.id & 0x01) << 3) | 0x01,
            (profile << 6)
                | ((self.sampling_frequency_index & 0x0F) << 2)
                | ((self.channel_configuration >> 2) & 0x01),
            ((self.channel_configuration & 0x03) << 6) | (((len >> 11) & 0x03) as u8),
            ((len >> 3) & 0xFF) as u8,
            (((len & 0x07) as u8) << 5) | (((full >> 6) & 0x1F) as u8),
            (((full & 0x3F) as u8) << 2) | (self.num_raw_data_blocks & 0x03),
        ])
    }
}

/// Parsed MPEG-4 `AudioSpecificConfig` (ASC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioSpecificConfig {
    pub object_type: u8,
    pub sampling_frequency_index: u8,
    pub sampling_frequency: u32,
    pub channel_configuration: u8,
}

impl AudioSpecificConfig {
    /// Parses an ASC byte slice (at least 2 bytes).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 2 {
            return Err(BsfError::Truncated(
                "AudioSpecificConfig shorter than 2 bytes",
            ));
        }
        let mut bit_pos = 0usize;
        let mut object_type = read_bits(data, &mut bit_pos, 5)? as u8;
        if object_type == 31 {
            object_type = 32u8.saturating_add(read_bits(data, &mut bit_pos, 6)? as u8);
        }
        let sampling_frequency_index = read_bits(data, &mut bit_pos, 4)? as u8;
        let sampling_frequency = if sampling_frequency_index == 0x0F {
            read_bits(data, &mut bit_pos, 24)?
        } else if (sampling_frequency_index as usize) < SAMPLE_RATES.len() {
            SAMPLE_RATES[sampling_frequency_index as usize]
        } else {
            return Err(BsfError::InvalidData(
                "ASC sampling_frequency_index reserved",
            ));
        };
        let channel_configuration = read_bits(data, &mut bit_pos, 4)? as u8;
        if channel_configuration > 7 {
            return Err(BsfError::Unsupported("ASC channel_configuration > 7"));
        }
        Ok(Self {
            object_type,
            sampling_frequency_index,
            sampling_frequency,
            channel_configuration,
        })
    }

    /// Encodes this ASC into a compact 2-byte record when possible.
    pub fn to_bytes(&self) -> Result<[u8; 2]> {
        if self.object_type > 30 || self.sampling_frequency_index >= 13 {
            return Err(BsfError::Unsupported("extended ASC encoding not supported"));
        }
        Ok([
            (self.object_type << 3) | (self.sampling_frequency_index >> 1),
            ((self.sampling_frequency_index & 0x01) << 7)
                | ((self.channel_configuration & 0x0F) << 3),
        ])
    }
}

/// Strips the ADTS header (7 or 9 bytes) from a single ADTS frame.
///
/// Returns `(asc_bytes, raw_aac_payload)`.
pub fn aac_adtstoasc(packet: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    if packet.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    let header = AdtsHeader::parse(packet)?;
    let hdr_len = header.header_len();
    let frame_len = header.frame_length as usize;
    if frame_len > packet.len() {
        return Err(BsfError::Truncated("ADTS frame shorter than frame_length"));
    }
    let asc = header.to_asc().to_vec();
    let payload = packet[hdr_len..frame_len].to_vec();
    Ok((asc, payload))
}

/// Parses an ADTS byte stream containing one or more frames.
///
/// Returns `(asc_bytes, raw_aac_frames)`.
pub fn aac_adtstoasc_stream(data: &[u8]) -> Result<(Vec<u8>, Vec<Vec<u8>>)> {
    if data.len() > MAX_PACKET_SIZE {
        return Err(BsfError::SizeLimitExceeded);
    }
    let mut pos = 0usize;
    let mut asc = None;
    let mut frames = Vec::new();
    while pos < data.len() {
        let header = AdtsHeader::parse(&data[pos..])?;
        let hdr_len = header.header_len();
        let frame_len = header.frame_length as usize;
        let end = pos
            .checked_add(frame_len)
            .ok_or(BsfError::SizeLimitExceeded)?;
        if end > data.len() {
            return Err(BsfError::Truncated("ADTS stream frame truncated"));
        }
        if asc.is_none() {
            asc = Some(header.to_asc().to_vec());
        }
        frames.push(data[pos + hdr_len..end].to_vec());
        pos = end;
        if frames.len() >= MAX_UNIT_COUNT {
            return Err(BsfError::SizeLimitExceeded);
        }
    }
    let asc = asc.ok_or(BsfError::InvalidData("empty ADTS stream"))?;
    Ok((asc, frames))
}

/// Synthesizes a 7-byte ADTS header from an ASC and prepends it to `raw_frame`.
pub fn aac_asctoadts(asc: &[u8], raw_frame: &[u8]) -> Result<Vec<u8>> {
    let config = AudioSpecificConfig::parse(asc)?;
    let total_len = raw_frame
        .len()
        .checked_add(7)
        .ok_or(BsfError::SizeLimitExceeded)?;
    if total_len > MAX_ADTS_FRAME_LENGTH {
        return Err(BsfError::InvalidData(
            "AAC frame exceeds 13-bit ADTS frame_length",
        ));
    }
    let header = AdtsHeader {
        id: 0,
        layer: 0,
        protection_absent: true,
        object_type: config.object_type,
        sampling_frequency_index: config.sampling_frequency_index,
        channel_configuration: config.channel_configuration,
        frame_length: total_len as u16,
        buffer_fullness: 0x7FF,
        num_raw_data_blocks: 0,
    };
    let hdr = header.encode()?;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(raw_frame);
    Ok(out)
}

fn read_bits(data: &[u8], bit_pos: &mut usize, count: usize) -> Result<u32> {
    if count > 32 {
        return Err(BsfError::InvalidData("bit read exceeds 32 bits"));
    }
    let mut val = 0u32;
    for _ in 0..count {
        let byte_idx = *bit_pos / 8;
        let bit_idx = 7 - (*bit_pos % 8);
        if byte_idx >= data.len() {
            return Err(BsfError::Truncated(
                "bitstream ended while reading ASC bits",
            ));
        }
        val = (val << 1) | (((data[byte_idx] >> bit_idx) & 0x01) as u32);
        *bit_pos += 1;
    }
    Ok(val)
}
