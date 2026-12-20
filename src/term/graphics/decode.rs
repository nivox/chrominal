use std::io::Cursor;

pub fn decode_image_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>, bool), String> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let (w, h, rgb) = decode_jpeg_rgb(bytes)?;
        Ok((w, h, rgb, true))
    } else {
        let (w, h, rgb) = decode_png_rgb(bytes)?;
        Ok((w, h, rgb, false))
    }
}

pub fn decode_jpeg_rgb(jpeg_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = zune_jpeg::JpegDecoder::new(jpeg_bytes);
    let pixels = decoder
        .decode()
        .map_err(|e| format!("JPEG decode error: {e}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| "JPEG missing header info".to_string())?;
    let w = info.width as u32;
    let h = info.height as u32;
    let expected_rgb = (w as usize) * (h as usize) * 3;
    let rgb = if pixels.len() == expected_rgb {
        pixels
    } else if pixels.len() == (w as usize) * (h as usize) {
        let mut out = Vec::with_capacity(expected_rgb);
        for g in pixels {
            out.extend_from_slice(&[g, g, g]);
        }
        out
    } else if pixels.len() == (w as usize) * (h as usize) * 4 {
        let mut out = Vec::with_capacity(expected_rgb);
        for px in pixels.as_chunks::<4>().0 {
            out.extend_from_slice(&px[..3]);
        }
        out
    } else {
        return Err(format!(
            "unexpected JPEG output size: {} for {w}x{h}",
            pixels.len()
        ));
    };
    Ok((w, h, rgb))
}

pub fn decode_png_rgb(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG header decode error: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG frame decode error: {e}"))?;
    let raw = &buf[..info.buffer_size()];
    let rgb = match info.color_type {
        png::ColorType::Rgb => {
            buf.truncate(info.buffer_size());
            buf
        }
        png::ColorType::Rgba => {
            let mut out = Vec::with_capacity((info.width * info.height * 3) as usize);
            for px in raw.as_chunks::<4>().0 {
                out.extend_from_slice(&px[..3]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 3) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 3) as usize);
            for px in raw.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0]]);
            }
            out
        }
        other => return Err(format!("unsupported PNG color type: {other:?}")),
    };
    Ok((info.width, info.height, rgb))
}
