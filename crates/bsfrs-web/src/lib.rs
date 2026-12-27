//! Minimal `wasm32-unknown-unknown` exports for the `bsfrs` browser studio.

use std::slice;

use bsfrs_core::{
    aac_adtstoasc, filter_av1_obus, filter_h264_annexb, filter_hevc_annexb,
    h264_mp4toannexb_packet, hevc_mp4toannexb_packet, inspect_av1_obus, inspect_h264_annexb,
    inspect_hevc_annexb, nal_type_name_h264, nal_type_name_hevc, obu_type_name_av1, FilterMode,
};

static mut LAST_OUT_LEN: usize = 0;

/// Allocates `len` bytes in WASM linear memory for host writes.
#[no_mangle]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Frees a buffer previously returned by `wasm_alloc` or an output function.
///
/// # Safety
/// `ptr` must have been allocated with capacity `len`.
#[no_mangle]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        let _ = Vec::from_raw_parts(ptr, 0, len);
    }
}

/// Returns the byte length of the last output buffer returned by this module.
#[no_mangle]
pub extern "C" fn wasm_last_len() -> usize {
    unsafe { LAST_OUT_LEN }
}

fn export_bytes(mut data: Vec<u8>) -> *mut u8 {
    data.shrink_to_fit();
    let len = data.len();
    let ptr = data.as_mut_ptr();
    unsafe {
        LAST_OUT_LEN = len;
    }
    std::mem::forget(data);
    ptr
}

/// Inspects an H.264 Annex-B buffer and returns a UTF-8 JSON summary.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_inspect_h264(ptr: *const u8, len: usize) -> *mut u8 {
    let data = if ptr.is_null() || len == 0 {
        &[]
    } else {
        slice::from_raw_parts(ptr, len)
    };
    let nals = inspect_h264_annexb(data);
    let mut json = String::from("[");
    for (i, n) in nals.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!(
            "{{\"offset\":{},\"len\":{},\"type\":{},\"name\":\"{}\",\"idr\":{}}}",
            n.offset,
            n.len,
            n.nal_unit_type,
            nal_type_name_h264(n.nal_unit_type),
            n.is_idr
        ));
    }
    json.push(']');
    export_bytes(json.into_bytes())
}

/// Inspects an HEVC Annex-B buffer and returns a UTF-8 JSON summary.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_inspect_hevc(ptr: *const u8, len: usize) -> *mut u8 {
    let data = if ptr.is_null() || len == 0 {
        &[]
    } else {
        slice::from_raw_parts(ptr, len)
    };
    let nals = inspect_hevc_annexb(data);
    let mut json = String::from("[");
    for (i, n) in nals.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!(
            "{{\"offset\":{},\"len\":{},\"type\":{},\"name\":\"{}\",\"irap\":{}}}",
            n.offset,
            n.len,
            n.nal_unit_type,
            nal_type_name_hevc(n.nal_unit_type),
            n.is_irap
        ));
    }
    json.push(']');
    export_bytes(json.into_bytes())
}

/// Inspects an AV1 OBU buffer and returns a UTF-8 JSON summary.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_inspect_av1(ptr: *const u8, len: usize) -> *mut u8 {
    let data = if ptr.is_null() || len == 0 {
        &[]
    } else {
        slice::from_raw_parts(ptr, len)
    };
    let out = match inspect_av1_obus(data) {
        Ok(obus) => {
            let mut json = String::from("[");
            for (i, o) in obus.iter().enumerate() {
                if i > 0 {
                    json.push(',');
                }
                json.push_str(&format!(
                    "{{\"offset\":{},\"len\":{},\"type\":{},\"name\":\"{}\"}}",
                    o.offset,
                    o.total_len,
                    o.obu_type,
                    obu_type_name_av1(o.obu_type)
                ));
            }
            json.push(']');
            json
        }
        Err(err) => format!("{{\"error\":\"{err}\"}}"),
    };
    export_bytes(out.into_bytes())
}

/// Converts an H.264 AVCC packet to Annex-B.
///
/// # Safety
/// Pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn wasm_h264_mp4toannexb(
    extra_ptr: *const u8,
    extra_len: usize,
    pkt_ptr: *const u8,
    pkt_len: usize,
) -> *mut u8 {
    let extra = slice::from_raw_parts(extra_ptr, extra_len);
    let pkt = slice::from_raw_parts(pkt_ptr, pkt_len);
    let out = h264_mp4toannexb_packet(extra, pkt).unwrap_or_default();
    export_bytes(out)
}

/// Converts an HEVC HVCC packet to Annex-B.
///
/// # Safety
/// Pointers must be valid for their declared lengths.
#[no_mangle]
pub unsafe extern "C" fn wasm_hevc_mp4toannexb(
    extra_ptr: *const u8,
    extra_len: usize,
    pkt_ptr: *const u8,
    pkt_len: usize,
) -> *mut u8 {
    let extra = slice::from_raw_parts(extra_ptr, extra_len);
    let pkt = slice::from_raw_parts(pkt_ptr, pkt_len);
    let out = hevc_mp4toannexb_packet(extra, pkt).unwrap_or_default();
    export_bytes(out)
}

/// Strips an AAC ADTS header and returns `[asc_len, asc..., raw...]`.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_aac_adtstoasc(ptr: *const u8, len: usize) -> *mut u8 {
    let data = slice::from_raw_parts(ptr, len);
    match aac_adtstoasc(data) {
        Ok((asc, raw)) => {
            let mut out = Vec::with_capacity(1 + asc.len() + raw.len());
            out.push(asc.len() as u8);
            out.extend_from_slice(&asc);
            out.extend_from_slice(&raw);
            export_bytes(out)
        }
        Err(_) => export_bytes(Vec::new()),
    }
}

/// Drops H.264 SEI (6) and AUD (9) units from an Annex-B buffer.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_h264_strip_sei_aud(ptr: *const u8, len: usize) -> *mut u8 {
    let data = slice::from_raw_parts(ptr, len);
    export_bytes(filter_h264_annexb(data, FilterMode::Drop, &[6, 9]))
}

/// Drops HEVC SEI (39, 40) and AUD (35) units from an Annex-B buffer.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_hevc_strip_sei_aud(ptr: *const u8, len: usize) -> *mut u8 {
    let data = slice::from_raw_parts(ptr, len);
    export_bytes(filter_hevc_annexb(data, FilterMode::Drop, &[35, 39, 40]))
}

/// Drops AV1 Temporal Delimiter (2) and Padding (15) OBUs.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn wasm_av1_strip_td_pad(ptr: *const u8, len: usize) -> *mut u8 {
    let data = slice::from_raw_parts(ptr, len);
    export_bytes(filter_av1_obus(data, FilterMode::Drop, &[2, 15]).unwrap_or_default())
}
