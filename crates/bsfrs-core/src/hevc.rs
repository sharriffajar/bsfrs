//! HEVC (H.265) Annex-B and HVCC bitstream filtering.

use crate::error::{BsfError, Result, MAX_EXTRADATA_SIZE, MAX_PACKET_SIZE, MAX_UNIT_COUNT};
use crate::h264::{iter_annexb_nals, read_be_u16, read_nal_length, START_CODE_4};

/// Video Parameter Set.
pub const NAL_VPS: u8 = 32;
/// Sequence Parameter Set.
pub const NAL_SPS: u8 = 33;
/// Picture Parameter Set.
pub const NAL_PPS: u8 = 34;
/// Access Unit Delimiter.
pub const NAL_AUD: u8 = 35;
/// End of sequence.
pub const NAL_EOS: u8 = 36;
/// End of bitstream.
pub const NAL_EOB: u8 = 37;
/// Filler data.
pub const NAL_FD: u8 = 38;
/// Prefix SEI.
pub const NAL_SEI_PREFIX: u8 = 39;
/// Suffix SEI.
pub const NAL_SEI_SUFFIX: u8 = 40;

/// Metadata for a single HEVC NAL unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HevcNalInfo {
    /// 6-bit NAL unit type (`(header0 >> 1) & 0x3F`).
    pub nal_unit_type: u8,
    /// 6-bit `nuh_layer_id`.
    pub layer_id: u8,
    /// 3-bit `nuh_temporal_id_plus1`.
    pub temporal_id_plus1: u8,
    /// Byte offset of the NAL payload (first header byte) within the input buffer.
    pub offset: usize,
    /// Byte length of the NAL payload including its 2-byte header.
    pub len: usize,
    /// True for IRAP pictures (`BLA_W_LP..=CRA_NUT`, types 16..=21).
    pub is_irap: bool,
}

/// A single typed NAL array from an `hvcC` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HevcNalArray {
    pub array_completeness: bool,
    pub nal_unit_type: u8,
    pub nalus: Vec<Vec<u8>>,
}

/// Parsed ISO/IEC 14496-15 `HEVCDecoderConfigurationRecord` (`hvcC`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HevcDecoderConfig {
    /// Must be 1.
    pub configuration_version: u8,
    /// NAL length prefix size in bytes (1, 2, or 4).
    pub length_size: u8,
    /// Raw 22-byte prefix (excluding `numOfArrays`).
    pub header_bytes: [u8; 22],
    /// Parameter set arrays in record order.
    pub arrays: Vec<HevcNalArray>,
}

impl HevcDecoderConfig {
    /// Parses an `hvcC` extradata buffer.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() > MAX_EXTRADATA_SIZE {
            return Err(BsfError::SizeLimitExceeded);
        }
        if data.len() < 23 {
            return Err(BsfError::Truncated("hvcC header shorter than 23 bytes"));
        }
        let configuration_version = data[0];
        if configuration_version != 1 {
            return Err(BsfError::InvalidData("hvcC configurationVersion must be 1"));
        }
        let length_size_minus_one = data[21] & 0x03;
        let length_size = match length_size_minus_one {
            0 => 1,
            1 => 2,
            3 => 4,
            other => return Err(BsfError::InvalidLengthSize(other.saturating_add(1))),
        };
        let mut header_bytes = [0u8; 22];
        header_bytes.copy_from_slice(&data[..22]);

        let num_arrays = data[22] as usize;
        let mut pos = 23usize;
        let mut arrays = Vec::with_capacity(num_arrays.min(16));
        let mut total_units = 0usize;

        for _ in 0..num_arrays {
            if pos >= data.len() {
                return Err(BsfError::Truncated("hvcC array header truncated"));
            }
            let array_byte = data[pos];
            pos += 1;
            let array_completeness = (array_byte & 0x80) != 0;
            let nal_unit_type = array_byte & 0x3F;
            let num_nalus = read_be_u16(data, &mut pos, "hvcC numNalus")? as usize;
            let mut nalus = Vec::with_capacity(num_nalus.min(16));
            for _ in 0..num_nalus {
                total_units += 1;
                if total_units > MAX_UNIT_COUNT {
                    return Err(BsfError::SizeLimitExceeded);
                }
                let nal_len = read_be_u16(data, &mut pos, "hvcC nalUnitLength")? as usize;
                if nal_len == 0 {
                    return Err(BsfError::InvalidData("hvcC contains empty NAL unit"));
                }
                let end = pos
                    .checked_add(nal_len)
                    .ok_or(BsfError::SizeLimitExceeded)?;
                if end > data.len() {
                    return Err(BsfError::Truncated("hvcC NAL unit truncated"));
                }
                nalus.push(data[pos..end].to_vec());
                pos = end;
            }
            arrays.push(HevcNalArray {
                array_completeness,
                nal_unit_type,
                nalus,
            });
        }

        Ok(Self {
            configuration_version,
            length_size,
            header_bytes,
            arrays,
        })
    }

    /// Formats all parameter set arrays (VPS, SPS, PPS, prefix SEI, etc.) in
    /// record order with 4-byte Annex-B start codes, matching FFmpeg `hevc_mp4toannexb`.
    pub fn to_annexb_param_sets(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for arr in &self.arrays {
            for nal in &arr.nalus {
                out.extend_from_slice(&START_CODE_4);
                out.extend_from_slice(nal);
            }
        }
        out
    }

    /// Returns all VPS NAL units.
    pub fn vps(&self) -> Vec<&[u8]> {
        self.units_of_type(NAL_VPS)
    }

    /// Returns all SPS NAL units.
    pub fn sps(&self) -> Vec<&[u8]> {
        self.units_of_type(NAL_SPS)
    }

    /// Returns all PPS NAL units.
    pub fn pps(&self) -> Vec<&[u8]> {
        self.units_of_type(NAL_PPS)
    }

    fn units_of_type(&self, nal_type: u8) -> Vec<&[u8]> {
        let mut out = Vec::new();
        for arr in &self.arrays {
            if arr.nal_unit_type == nal_type {
                for nal in &arr.nalus {
                    out.push(nal.as_slice());
                }
            }
        }
        out
    }
}

/// Stateful HEVC `mp4toannexb` bitstream filter.
#[derive(Debug, Clone)]
pub struct HevcMp4ToAnnexB {
    config: HevcDecoderConfig,
    param_sets_annexb: Vec<u8>,
}

impl HevcMp4ToAnnexB {
    /// Creates a new filter from raw `hvcC` extradata.
    pub fn new(extradata: &[u8]) -> Result<Self> {
        let config = HevcDecoderConfig::parse(extradata)?;
        Ok(Self::from_config(config))
    }

    /// Creates a new filter from a parsed [`HevcDecoderConfig`].
    pub fn from_config(config: HevcDecoderConfig) -> Self {
        let param_sets_annexb = config.to_annexb_param_sets();
        Self {
            config,
            param_sets_annexb,
        }
    }

    /// Returns the parsed `hvcC` configuration.
    pub fn config(&self) -> &HevcDecoderConfig {
        &self.config
    }

    /// Converts a single HVCC length-prefixed packet to Annex-B format.
    pub fn filter_packet(&mut self, packet: &[u8]) -> Result<Vec<u8>> {
        if packet.len() > MAX_PACKET_SIZE {
            return Err(BsfError::SizeLimitExceeded);
        }
        let len_size = self.config.length_size as usize;
        let mut pos = 0usize;
        let mut unit_count = 0usize;
        let mut has_param_sets = false;
        let mut injected = false;
        let mut out = Vec::with_capacity(
            packet
                .len()
                .saturating_add(self.param_sets_annexb.len())
                .saturating_add(16),
        );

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
                return Err(BsfError::Truncated("HVCC NAL unit exceeds packet boundary"));
            }
            let nal = &packet[pos..end];
            pos = end;

            let nal_type = (nal[0] >> 1) & 0x3F;
            let is_irap = (16..=21).contains(&nal_type);
            if matches!(nal_type, NAL_VPS | NAL_SPS | NAL_PPS) {
                has_param_sets = true;
            }
            if is_irap && !has_param_sets && !injected && !self.param_sets_annexb.is_empty() {
                out.extend_from_slice(&self.param_sets_annexb);
                injected = true;
            }

            if out
                .len()
                .checked_add(4 + nal.len())
                .map_or(true, |n| n > MAX_PACKET_SIZE)
            {
                return Err(BsfError::SizeLimitExceeded);
            }
            out.extend_from_slice(&START_CODE_4);
            out.extend_from_slice(nal);
        }

        Ok(out)
    }
}

/// Stateless helper converting one HVCC packet to Annex-B using `hvcC` extradata.
pub fn hevc_mp4toannexb_packet(extradata: &[u8], packet: &[u8]) -> Result<Vec<u8>> {
    let mut filter = HevcMp4ToAnnexB::new(extradata)?;
    filter.filter_packet(packet)
}

/// Inspects all HEVC NAL units in an Annex-B buffer.
pub fn inspect_hevc_annexb(data: &[u8]) -> Vec<HevcNalInfo> {
    let base = data.as_ptr() as usize;
    let mut out = Vec::new();
    for nal in iter_annexb_nals(data) {
        if nal.len() < 2 {
            continue;
        }
        let nal_unit_type = (nal[0] >> 1) & 0x3F;
        let layer_id = ((nal[0] & 0x01) << 5) | ((nal[1] >> 3) & 0x1F);
        let temporal_id_plus1 = nal[1] & 0x07;
        out.push(HevcNalInfo {
            nal_unit_type,
            layer_id,
            temporal_id_plus1,
            offset: nal.as_ptr() as usize - base,
            len: nal.len(),
            is_irap: (16..=21).contains(&nal_unit_type),
        });
        if out.len() >= MAX_UNIT_COUNT {
            break;
        }
    }
    out
}

/// Inspects all HEVC NAL units in an HVCC length-prefixed buffer.
pub fn inspect_hevc_hvcc(data: &[u8], length_size: u8) -> Result<Vec<HevcNalInfo>> {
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
            return Err(BsfError::Truncated("HVCC NAL unit exceeds buffer boundary"));
        }
        if nal_len >= 2 {
            let nal_unit_type = (data[pos] >> 1) & 0x3F;
            let layer_id = ((data[pos] & 0x01) << 5) | ((data[pos + 1] >> 3) & 0x1F);
            let temporal_id_plus1 = data[pos + 1] & 0x07;
            out.push(HevcNalInfo {
                nal_unit_type,
                layer_id,
                temporal_id_plus1,
                offset: pos,
                len: nal_len,
                is_irap: (16..=21).contains(&nal_unit_type),
            });
        }
        pos = end;
        if out.len() >= MAX_UNIT_COUNT {
            return Err(BsfError::SizeLimitExceeded);
        }
    }
    Ok(out)
}
