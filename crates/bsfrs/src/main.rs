//! Minimal CLI for inspecting and filtering bitstreams with `bsfrs`.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::process::ExitCode;

use bsfrs_core::{
    aac_adtstoasc, aac_asctoadts, filter_av1_obus, filter_h264_annexb, filter_hevc_annexb,
    h264_annexb_to_mp4, h264_mp4toannexb_packet, hevc_mp4toannexb_packet, inspect_av1_obus,
    inspect_h264_annexb, inspect_hevc_annexb, nal_type_name_h264, nal_type_name_hevc,
    obu_type_name_av1, FilterMode,
};

fn usage() {
    eprintln!("bsfrs - pure-Rust bitstream filter CLI");
    eprintln!("Usage:");
    eprintln!("  bsfrs inspect-h264 <input.h264>");
    eprintln!("  bsfrs inspect-hevc <input.hevc>");
    eprintln!("  bsfrs inspect-av1 <input.obu>");
    eprintln!("  bsfrs h264-mp4toannexb <avcc.bin> <packet.bin> <output.h264>");
    eprintln!("  bsfrs h264-annexbtomp4 <input.h264> <length_size> <avcc.bin> <output.bin>");
    eprintln!("  bsfrs hevc-mp4toannexb <hvcc.bin> <packet.bin> <output.hevc>");
    eprintln!("  bsfrs aac-adtstoasc <input.aac> <asc.bin> <output.raw>");
    eprintln!("  bsfrs aac-asctoadts <asc.bin> <input.raw> <output.aac>");
    eprintln!("  bsfrs filter-h264 <keep|drop> <types_csv> <input.h264> <output.h264>");
    eprintln!("  bsfrs filter-hevc <keep|drop> <types_csv> <input.hevc> <output.hevc>");
    eprintln!("  bsfrs filter-av1 <keep|drop> <types_csv> <input.obu> <output.obu>");
}

fn parse_mode(s: &str) -> Result<FilterMode, String> {
    match s {
        "keep" => Ok(FilterMode::Keep),
        "drop" => Ok(FilterMode::Drop),
        _ => Err(format!("invalid filter mode: {s} (expected keep or drop)")),
    }
}

fn parse_types(s: &str) -> Result<Vec<u8>, String> {
    s.split(',')
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.parse::<u8>()
                .map_err(|e| format!("invalid type '{part}': {e}"))
        })
        .collect()
}

fn run(args: &[String]) -> Result<(), String> {
    let cmd = args.first().map(String::as_str).unwrap_or("");
    match cmd {
        "inspect-h264" if args.len() == 2 => {
            let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
            for nal in inspect_h264_annexb(&data) {
                println!(
                    "offset={} len={} type={} ({}) ref_idc={} idr={}",
                    nal.offset,
                    nal.len,
                    nal.nal_unit_type,
                    nal_type_name_h264(nal.nal_unit_type),
                    nal.nal_ref_idc,
                    nal.is_idr
                );
            }
            Ok(())
        }
        "inspect-hevc" if args.len() == 2 => {
            let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
            for nal in inspect_hevc_annexb(&data) {
                println!(
                    "offset={} len={} type={} ({}) layer={} tid+1={} irap={}",
                    nal.offset,
                    nal.len,
                    nal.nal_unit_type,
                    nal_type_name_hevc(nal.nal_unit_type),
                    nal.layer_id,
                    nal.temporal_id_plus1,
                    nal.is_irap
                );
            }
            Ok(())
        }
        "inspect-av1" if args.len() == 2 => {
            let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let obus = inspect_av1_obus(&data).map_err(|e| e.to_string())?;
            for obu in obus {
                println!(
                    "offset={} total_len={} type={} ({}) ext={} tid={} sid={}",
                    obu.offset,
                    obu.total_len,
                    obu.obu_type,
                    obu_type_name_av1(obu.obu_type),
                    obu.extension_flag,
                    obu.temporal_id,
                    obu.spatial_id
                );
            }
            Ok(())
        }
        "h264-mp4toannexb" if args.len() == 4 => {
            let avcc = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let pkt = fs::read(&args[2]).map_err(|e| e.to_string())?;
            let out = h264_mp4toannexb_packet(&avcc, &pkt).map_err(|e| e.to_string())?;
            fs::write(&args[3], out).map_err(|e| e.to_string())
        }
        "h264-annexbtomp4" if args.len() == 5 => {
            let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let len_size = args[2].parse::<u8>().map_err(|e| e.to_string())?;
            let (avcc, mp4) = h264_annexb_to_mp4(&data, len_size).map_err(|e| e.to_string())?;
            fs::write(&args[3], avcc).map_err(|e| e.to_string())?;
            fs::write(&args[4], mp4).map_err(|e| e.to_string())
        }
        "hevc-mp4toannexb" if args.len() == 4 => {
            let hvcc = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let pkt = fs::read(&args[2]).map_err(|e| e.to_string())?;
            let out = hevc_mp4toannexb_packet(&hvcc, &pkt).map_err(|e| e.to_string())?;
            fs::write(&args[3], out).map_err(|e| e.to_string())
        }
        "aac-adtstoasc" if args.len() == 4 => {
            let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let (asc, raw) = aac_adtstoasc(&data).map_err(|e| e.to_string())?;
            fs::write(&args[2], asc).map_err(|e| e.to_string())?;
            fs::write(&args[3], raw).map_err(|e| e.to_string())
        }
        "aac-asctoadts" if args.len() == 4 => {
            let asc = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let raw = fs::read(&args[2]).map_err(|e| e.to_string())?;
            let adts = aac_asctoadts(&asc, &raw).map_err(|e| e.to_string())?;
            fs::write(&args[3], adts).map_err(|e| e.to_string())
        }
        "filter-h264" if args.len() == 5 => {
            let mode = parse_mode(&args[1])?;
            let types = parse_types(&args[2])?;
            let data = fs::read(&args[3]).map_err(|e| e.to_string())?;
            let out = filter_h264_annexb(&data, mode, &types);
            fs::write(&args[4], out).map_err(|e| e.to_string())
        }
        "filter-hevc" if args.len() == 5 => {
            let mode = parse_mode(&args[1])?;
            let types = parse_types(&args[2])?;
            let data = fs::read(&args[3]).map_err(|e| e.to_string())?;
            let out = filter_hevc_annexb(&data, mode, &types);
            fs::write(&args[4], out).map_err(|e| e.to_string())
        }
        "filter-av1" if args.len() == 5 => {
            let mode = parse_mode(&args[1])?;
            let types = parse_types(&args[2])?;
            let data = fs::read(&args[3]).map_err(|e| e.to_string())?;
            let out = filter_av1_obus(&data, mode, &types).map_err(|e| e.to_string())?;
            fs::write(&args[4], out).map_err(|e| e.to_string())
        }
        _ => {
            usage();
            Err("invalid arguments".to_string())
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
