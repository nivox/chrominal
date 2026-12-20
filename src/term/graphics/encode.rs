use std::io::Write;
use std::os::unix::ffi::OsStrExt;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use super::transfer::LocalTransfer;

pub const PAGE_BASE_Z: i32 = -2_000_000_000;
const CHUNK_SIZE: usize = 4096;

#[derive(Debug, Clone, Copy)]
pub struct ImageSpec {
    pub width: u32,
    pub height: u32,
    pub image_id: u32,
    pub placement_id: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct PlaceRect {
    pub col: u16,
    pub row: u16,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub dst_cols: Option<u16>,
    pub dst_rows: Option<u16>,
    pub z: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct CellRect {
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

pub fn encode_whole_png_frame(
    png_bytes: &[u8],
    image_id: u32,
    placement_id: u32,
    rect: CellRect,
) -> Vec<u8> {
    let b64 = BASE64.encode(png_bytes);
    let mut out = Vec::with_capacity(b64.len() + 256);
    out.extend_from_slice(format!("\x1b[{};{}H", rect.row + 1, rect.col + 1).as_bytes());
    write_chunked_apc(
        &mut out,
        &format!(
            "a=T,f=100,t=d,i={image_id},p={placement_id},c={},r={},q=2,C=1,z={PAGE_BASE_Z}",
            rect.cols, rect.rows
        ),
        b64.as_bytes(),
    );
    out
}

fn format_place_extras(place: PlaceRect) -> String {
    let mut extras = String::new();
    if place.offset_x > 0 {
        extras.push_str(&format!(",X={}", place.offset_x));
    }
    if place.offset_y > 0 {
        extras.push_str(&format!(",Y={}", place.offset_y));
    }
    if let Some(c) = place.dst_cols {
        extras.push_str(&format!(",c={c}"));
    }
    if let Some(r) = place.dst_rows {
        extras.push_str(&format!(",r={r}"));
    }
    extras
}

pub fn encode_png_upload_and_place(
    out: &mut Vec<u8>,
    png_bytes: &[u8],
    spec: ImageSpec,
    place: PlaceRect,
) {
    let b64 = BASE64.encode(png_bytes);
    out.extend_from_slice(format!("\x1b[{};{}H", place.row + 1, place.col + 1).as_bytes());
    let extras = format_place_extras(place);
    let header = format!(
        "a=T,f=100,t=d,i={},p={},q=2,C=1,z={}{extras}",
        spec.image_id, spec.placement_id, place.z
    );
    write_chunked_apc(out, &header, b64.as_bytes());
}

pub fn encode_rgb_upload_and_place(
    out: &mut Vec<u8>,
    rgb: &[u8],
    spec: ImageSpec,
    place: PlaceRect,
    local_tx: &mut LocalTransfer,
) {
    out.extend_from_slice(format!("\x1b[{};{}H", place.row + 1, place.col + 1).as_bytes());
    let extras = format_place_extras(place);

    match local_tx {
        LocalTransfer::SharedMem(shm) => {
            if let Ok(name) = shm.write_rgb(rgb) {
                let b64 = BASE64.encode(name.as_bytes());
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=T,f=24,t=s,s={},v={},S={},i={},p={},q=2,C=1,z={}{extras};{b64}\x1b\\",
                        spec.width,
                        spec.height,
                        rgb.len(),
                        spec.image_id,
                        spec.placement_id,
                        place.z
                    )
                    .as_bytes(),
                );
                return;
            }
        }
        LocalTransfer::TempFile(dir) => {
            if let Ok(path) = dir.write_rgb_file(rgb) {
                let b64 = BASE64.encode(path.as_os_str().as_bytes());
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=T,f=24,t=t,s={},v={},i={},p={},q=2,C=1,z={}{extras};{b64}\x1b\\",
                        spec.width, spec.height, spec.image_id, spec.placement_id, place.z
                    )
                    .as_bytes(),
                );
                return;
            }
        }
        LocalTransfer::Inline => {}
    }

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(3));
    let compressed = encoder
        .write_all(rgb)
        .and_then(|()| encoder.finish())
        .unwrap_or_default();
    let b64 = BASE64.encode(&compressed);
    let header = format!(
        "a=T,f=24,t=d,o=z,s={},v={},i={},p={},q=2,C=1,z={}{extras}",
        spec.width, spec.height, spec.image_id, spec.placement_id, place.z
    );
    write_chunked_apc(out, &header, b64.as_bytes());
}

pub fn encode_placement(out: &mut Vec<u8>, image_id: u32, placement_id: u32, place: PlaceRect) {
    out.extend_from_slice(format!("\x1b[{};{}H", place.row + 1, place.col + 1).as_bytes());
    out.extend_from_slice(
        format!(
            "\x1b_Ga=p,i={image_id},p={placement_id},x={},y={},w={},h={},X={},Y={},q=2,C=1,z={};\x1b\\",
            place.src_x, place.src_y, place.src_w, place.src_h, place.offset_x, place.offset_y, place.z
        )
        .as_bytes(),
    );
}

pub fn encode_delete_placement(out: &mut Vec<u8>, image_id: u32, placement_id: u32) {
    out.extend_from_slice(
        format!("\x1b_Ga=d,d=i,i={image_id},p={placement_id},q=2;\x1b\\").as_bytes(),
    );
}

pub fn encode_delete_image(out: &mut Vec<u8>, image_id: u32) {
    out.extend_from_slice(format!("\x1b_Ga=d,d=I,i={image_id},q=2;\x1b\\").as_bytes());
}

pub fn encode_delete_all(out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b_Ga=d,d=A,q=2;\x1b\\");
}

fn write_chunked_apc(out: &mut Vec<u8>, header: &str, payload: &[u8]) {
    let mut offset = 0;
    let mut first = true;
    while offset < payload.len() || first {
        let end = (offset + CHUNK_SIZE).min(payload.len());
        let more = if end < payload.len() { 1 } else { 0 };
        if first {
            out.extend_from_slice(format!("\x1b_G{header},m={more};").as_bytes());
            first = false;
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(&payload[offset..end]);
        out.extend_from_slice(b"\x1b\\");
        offset = end;
        if more == 0 {
            break;
        }
    }
}
