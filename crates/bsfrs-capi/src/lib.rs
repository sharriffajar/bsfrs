//! C ABI surface for `bsfrs` (`libbsfrs.so.0`).
//!
//! All exported functions validate pointers, bound lengths, and wrap bodies in
//! `std::panic::catch_unwind` so Rust panics never unwind across FFI boundaries.

use std::ffi::c_char;
use std::panic::catch_unwind;
use std::slice;

use bsfrs_core::{
    aac_adtstoasc, aac_asctoadts, filter_av1_obus, filter_h264_annexb, filter_hevc_annexb,
    h264_annexb_to_mp4, h264_mp4toannexb_packet, hevc_mp4toannexb_packet, inspect_h264_annexb,
    inspect_hevc_annexb, BsfError, FilterMode,
};

pub const BSFRS_OK: i32 = 0;
pub const BSFRS_ERR_NULL: i32 = -1;
pub const BSFRS_ERR_INVALID_DATA: i32 = -2;
pub const BSFRS_ERR_TRUNCATED: i32 = -3;
pub const BSFRS_ERR_LENGTH_SIZE: i32 = -4;
pub const BSFRS_ERR_UNSUPPORTED: i32 = -5;
pub const BSFRS_ERR_LIMIT: i32 = -6;
pub const BSFRS_ERR_BUF_TOO_SMALL: i32 = -7;
pub const BSFRS_ERR_PANIC: i32 = -99;

const VERSION: &[u8] = b"0.1.0\0";

fn map_err(err: BsfError) -> i32 {
    match err {
        BsfError::InvalidData(_) => BSFRS_ERR_INVALID_DATA,
        BsfError::Truncated(_) => BSFRS_ERR_TRUNCATED,
        BsfError::InvalidLengthSize(_) => BSFRS_ERR_LENGTH_SIZE,
        BsfError::Unsupported(_) => BSFRS_ERR_UNSUPPORTED,
        BsfError::SizeLimitExceeded => BSFRS_ERR_LIMIT,
    }
}

unsafe fn copy_out(src: &[u8], out_ptr: *mut u8, out_cap: usize, out_len: *mut usize) -> i32 {
    if out_len.is_null() {
        return BSFRS_ERR_NULL;
    }
    *out_len = src.len();
    if out_ptr.is_null() || out_cap < src.len() {
        return BSFRS_ERR_BUF_TOO_SMALL;
    }
    if !src.is_empty() {
        std::ptr::copy_nonoverlapping(src.as_ptr(), out_ptr, src.len());
    }
    BSFRS_OK
}

/// Returns the NUL-terminated library version string.
#[no_mangle]
pub extern "C" fn bsfrs_version() -> *const c_char {
    VERSION.as_ptr().cast::<c_char>()
}

/// Converts one H.264 AVCC packet to Annex-B using `avcC` extradata.
///
/// # Safety
/// Input and output pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_h264_mp4toannexb(
    extra_ptr: *const u8,
    extra_len: usize,
    pkt_ptr: *const u8,
    pkt_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if extra_ptr.is_null() || pkt_ptr.is_null() || out_len.is_null() {
            return BSFRS_ERR_NULL;
        }
        let extra = slice::from_raw_parts(extra_ptr, extra_len);
        let pkt = slice::from_raw_parts(pkt_ptr, pkt_len);
        match h264_mp4toannexb_packet(extra, pkt) {
            Ok(res) => copy_out(&res, out_ptr, out_cap, out_len),
            Err(err) => map_err(err),
        }
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Converts an H.264 Annex-B byte stream into `avcC` extradata and AVCC packets.
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_h264_annexbtomp4(
    in_ptr: *const u8,
    in_len: usize,
    length_size: u8,
    avcc_ptr: *mut u8,
    avcc_cap: usize,
    avcc_len: *mut usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() || avcc_len.is_null() || out_len.is_null() {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        match h264_annexb_to_mp4(data, length_size) {
            Ok((avcc, mp4)) => {
                let rc1 = copy_out(&avcc, avcc_ptr, avcc_cap, avcc_len);
                let rc2 = copy_out(&mp4, out_ptr, out_cap, out_len);
                if rc1 != BSFRS_OK {
                    rc1
                } else {
                    rc2
                }
            }
            Err(err) => map_err(err),
        }
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Converts one HEVC HVCC packet to Annex-B using `hvcC` extradata.
///
/// # Safety
/// Input and output pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_hevc_mp4toannexb(
    extra_ptr: *const u8,
    extra_len: usize,
    pkt_ptr: *const u8,
    pkt_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if extra_ptr.is_null() || pkt_ptr.is_null() || out_len.is_null() {
            return BSFRS_ERR_NULL;
        }
        let extra = slice::from_raw_parts(extra_ptr, extra_len);
        let pkt = slice::from_raw_parts(pkt_ptr, pkt_len);
        match hevc_mp4toannexb_packet(extra, pkt) {
            Ok(res) => copy_out(&res, out_ptr, out_cap, out_len),
            Err(err) => map_err(err),
        }
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Strips a 7- or 9-byte ADTS header into `AudioSpecificConfig` and raw AAC payload.
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_aac_adtstoasc(
    in_ptr: *const u8,
    in_len: usize,
    asc_ptr: *mut u8,
    asc_cap: usize,
    asc_len: *mut usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() || asc_len.is_null() || out_len.is_null() {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        match aac_adtstoasc(data) {
            Ok((asc, raw)) => {
                let rc1 = copy_out(&asc, asc_ptr, asc_cap, asc_len);
                let rc2 = copy_out(&raw, out_ptr, out_cap, out_len);
                if rc1 != BSFRS_OK {
                    rc1
                } else {
                    rc2
                }
            }
            Err(err) => map_err(err),
        }
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Prepends a synthesized 7-byte ADTS header to a raw AAC frame using `asc`.
///
/// # Safety
/// Input and output pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_aac_asctoadts(
    asc_ptr: *const u8,
    asc_len: usize,
    raw_ptr: *const u8,
    raw_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if asc_ptr.is_null() || raw_ptr.is_null() || out_len.is_null() {
            return BSFRS_ERR_NULL;
        }
        let asc = slice::from_raw_parts(asc_ptr, asc_len);
        let raw = slice::from_raw_parts(raw_ptr, raw_len);
        match aac_asctoadts(asc, raw) {
            Ok(adts) => copy_out(&adts, out_ptr, out_cap, out_len),
            Err(err) => map_err(err),
        }
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Counts NAL units in an H.264 Annex-B buffer.
///
/// # Safety
/// `in_ptr` must be valid for `in_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_count_h264_nals(in_ptr: *const u8, in_len: usize) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        inspect_h264_annexb(data).len().min(i32::MAX as usize) as i32
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Counts NAL units in an HEVC Annex-B buffer.
///
/// # Safety
/// `in_ptr` must be valid for `in_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_count_hevc_nals(in_ptr: *const u8, in_len: usize) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        inspect_hevc_annexb(data).len().min(i32::MAX as usize) as i32
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Filters H.264 Annex-B NAL units (`mode`: 0 = keep, 1 = drop).
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_filter_h264_annexb(
    in_ptr: *const u8,
    in_len: usize,
    mode: u8,
    types_ptr: *const u8,
    types_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() || out_len.is_null() || (types_len > 0 && types_ptr.is_null()) {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        let types = if types_len == 0 {
            &[]
        } else {
            slice::from_raw_parts(types_ptr, types_len)
        };
        let fm = if mode == 0 {
            FilterMode::Keep
        } else {
            FilterMode::Drop
        };
        let res = filter_h264_annexb(data, fm, types);
        copy_out(&res, out_ptr, out_cap, out_len)
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Filters HEVC Annex-B NAL units (`mode`: 0 = keep, 1 = drop).
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_filter_hevc_annexb(
    in_ptr: *const u8,
    in_len: usize,
    mode: u8,
    types_ptr: *const u8,
    types_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() || out_len.is_null() || (types_len > 0 && types_ptr.is_null()) {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        let types = if types_len == 0 {
            &[]
        } else {
            slice::from_raw_parts(types_ptr, types_len)
        };
        let fm = if mode == 0 {
            FilterMode::Keep
        } else {
            FilterMode::Drop
        };
        let res = filter_hevc_annexb(data, fm, types);
        copy_out(&res, out_ptr, out_cap, out_len)
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

/// Filters AV1 OBUs (`mode`: 0 = keep, 1 = drop).
///
/// # Safety
/// All non-null pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn bsfrs_filter_av1_obus(
    in_ptr: *const u8,
    in_len: usize,
    mode: u8,
    types_ptr: *const u8,
    types_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    catch_unwind(|| {
        if in_ptr.is_null() || out_len.is_null() || (types_len > 0 && types_ptr.is_null()) {
            return BSFRS_ERR_NULL;
        }
        let data = slice::from_raw_parts(in_ptr, in_len);
        let types = if types_len == 0 {
            &[]
        } else {
            slice::from_raw_parts(types_ptr, types_len)
        };
        let fm = if mode == 0 {
            FilterMode::Keep
        } else {
            FilterMode::Drop
        };
        match filter_av1_obus(data, fm, types) {
            Ok(res) => copy_out(&res, out_ptr, out_cap, out_len),
            Err(err) => map_err(err),
        }
    })
    .unwrap_or(BSFRS_ERR_PANIC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capi_fuzz_malformed_inputs_40000_iterations() {
        let mut state = 0xD1B5_4A32_D192_ED03u64;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        let mut buf = Vec::with_capacity(200);
        let mut extra = Vec::with_capacity(96);
        let mut out = vec![0u8; 512];
        let mut aux = vec![0u8; 512];
        let types = [6u8, 9, 32, 33, 34, 15];

        unsafe {
            assert_eq!(
                bsfrs_h264_mp4toannexb(
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                ),
                BSFRS_ERR_NULL
            );
            assert_eq!(bsfrs_count_h264_nals(std::ptr::null(), 0), BSFRS_ERR_NULL);
            assert_eq!(bsfrs_count_hevc_nals(std::ptr::null(), 0), BSFRS_ERR_NULL);

            for _ in 0..40_000 {
                let blen = (next_u64() % 180) as usize;
                let elen = (next_u64() % 80) as usize;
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
                let mode = (next_u64() & 1) as u8;
                let mut out_len = 0usize;
                let mut aux_len = 0usize;

                let rc = bsfrs_h264_mp4toannexb(
                    extra.as_ptr(),
                    extra.len(),
                    buf.as_ptr(),
                    buf.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                let rc = bsfrs_h264_annexbtomp4(
                    buf.as_ptr(),
                    buf.len(),
                    len_size,
                    aux.as_mut_ptr(),
                    aux.len(),
                    &mut aux_len,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                let rc = bsfrs_hevc_mp4toannexb(
                    extra.as_ptr(),
                    extra.len(),
                    buf.as_ptr(),
                    buf.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                let rc = bsfrs_aac_adtstoasc(
                    buf.as_ptr(),
                    buf.len(),
                    aux.as_mut_ptr(),
                    aux.len(),
                    &mut aux_len,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                let rc = bsfrs_aac_asctoadts(
                    extra.as_ptr(),
                    extra.len(),
                    buf.as_ptr(),
                    buf.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                assert!(bsfrs_count_h264_nals(buf.as_ptr(), buf.len()) >= 0);
                assert!(bsfrs_count_hevc_nals(buf.as_ptr(), buf.len()) >= 0);

                let rc = bsfrs_filter_h264_annexb(
                    buf.as_ptr(),
                    buf.len(),
                    mode,
                    types.as_ptr(),
                    types.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                let rc = bsfrs_filter_hevc_annexb(
                    buf.as_ptr(),
                    buf.len(),
                    mode,
                    types.as_ptr(),
                    types.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);

                let rc = bsfrs_filter_av1_obus(
                    buf.as_ptr(),
                    buf.len(),
                    mode,
                    types.as_ptr(),
                    types.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                );
                assert_ne!(rc, BSFRS_ERR_PANIC);
            }
        }
    }
}
