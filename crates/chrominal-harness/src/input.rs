pub fn encode_key(spec: &str, kitty_kbd_level: u8) -> Result<Vec<u8>, String> {
    let parts: Vec<&str> = spec.split('+').collect();
    if parts.is_empty() {
        return Err("empty key spec".to_string());
    }
    let mut shift = false;
    let mut alt = false;
    let mut ctrl = false;
    let mut super_key = false;

    for m in &parts[..parts.len() - 1] {
        match m.to_ascii_lowercase().as_str() {
            "shift" | "s" => shift = true,
            "alt" | "meta" | "m" => alt = true,
            "ctrl" | "control" | "c" => ctrl = true,
            "super" | "cmd" | "win" => super_key = true,
            other => return Err(format!("unknown key modifier: {other}")),
        }
    }

    let key = parts[parts.len() - 1];
    let has_mods = shift || alt || ctrl || super_key;
    let kitty_mod = 1u8
        + if shift { 1 } else { 0 }
        + if alt { 2 } else { 0 }
        + if ctrl { 4 } else { 0 }
        + if super_key { 8 } else { 0 };

    // Named keys
    match key.to_ascii_lowercase().as_str() {
        "esc" | "escape" => {
            return Ok(if kitty_kbd_level >= 1 {
                if has_mods {
                    format!("\x1b[27;{kitty_mod}u").into_bytes()
                } else {
                    b"\x1b[27u".to_vec()
                }
            } else {
                b"\x1b".to_vec()
            });
        }
        "enter" | "return" | "cr" => {
            return Ok(if has_mods && kitty_kbd_level >= 1 {
                format!("\x1b[13;{kitty_mod}u").into_bytes()
            } else {
                b"\r".to_vec()
            });
        }
        "tab" => {
            return Ok(if kitty_kbd_level >= 1 && has_mods {
                format!("\x1b[9;{kitty_mod}u").into_bytes()
            } else if shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            });
        }
        "backspace" | "bs" => {
            return Ok(if has_mods && kitty_kbd_level >= 1 {
                format!("\x1b[127;{kitty_mod}u").into_bytes()
            } else {
                b"\x7f".to_vec()
            });
        }
        "delete" | "del" => return Ok(csi_tilde(3, has_mods, kitty_mod)),
        "home" => return Ok(csi_tilde(1, has_mods, kitty_mod)),
        "end" => return Ok(csi_tilde(4, has_mods, kitty_mod)),
        "pageup" | "pgup" => return Ok(csi_tilde(5, has_mods, kitty_mod)),
        "pagedown" | "pgdn" => return Ok(csi_tilde(6, has_mods, kitty_mod)),
        "up" => return Ok(csi_arrow(b'A', has_mods, kitty_mod)),
        "down" => return Ok(csi_arrow(b'B', has_mods, kitty_mod)),
        "right" => return Ok(csi_arrow(b'C', has_mods, kitty_mod)),
        "left" => return Ok(csi_arrow(b'D', has_mods, kitty_mod)),
        "space" => {
            return Ok(if kitty_kbd_level >= 1 && has_mods {
                format!("\x1b[32;{kitty_mod}u").into_bytes()
            } else if ctrl {
                vec![0]
            } else {
                b" ".to_vec()
            });
        }
        _ => {}
    }

    let mut chars = key.chars();
    let ch = chars
        .next()
        .ok_or_else(|| format!("empty key name in '{spec}'"))?;
    if chars.next().is_some() {
        return Err(format!("unknown key name: '{key}'"));
    }

    if !has_mods {
        let mut buf = [0u8; 4];
        return Ok(ch.encode_utf8(&mut buf).as_bytes().to_vec());
    }

    if kitty_kbd_level >= 1 {
        let cp = ch as u32;
        return Ok(format!("\x1b[{cp};{kitty_mod}u").into_bytes());
    }

    // Legacy VT encoding for modified single chars
    let mut out = Vec::new();
    if alt {
        out.push(0x1b);
    }
    if ctrl && ch.is_ascii_alphabetic() {
        let byte = (ch.to_ascii_lowercase() as u8) - b'a' + 1;
        out.push(byte);
    } else if shift && ch.is_ascii_lowercase() {
        out.push(ch.to_ascii_uppercase() as u8);
    } else {
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    }
    Ok(out)
}

fn csi_arrow(letter: u8, has_mods: bool, kitty_mod: u8) -> Vec<u8> {
    if has_mods {
        format!("\x1b[1;{kitty_mod}{}", letter as char).into_bytes()
    } else {
        vec![0x1b, b'[', letter]
    }
}

fn csi_tilde(num: u8, has_mods: bool, kitty_mod: u8) -> Vec<u8> {
    if has_mods {
        format!("\x1b[{num};{kitty_mod}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

/// Encode an SGR / SGR-pixel mouse event (mode 1006 / 1016).
pub fn encode_mouse(action: &str, button: u8, x: u16, y: u16) -> Result<Vec<u8>, String> {
    let btn = button.min(2);
    let (cb, suffix) = match action.to_ascii_lowercase().as_str() {
        "down" | "press" => (btn, 'M'),
        "up" | "release" => (btn, 'm'),
        "move" => (35, 'M'),
        "drag" => (32 + btn, 'M'),
        "wheel_up" => (64, 'M'),
        "wheel_down" => (65, 'M'),
        other => return Err(format!("unknown mouse action: {other}")),
    };
    Ok(format!("\x1b[<{cb};{x};{y}{suffix}").into_bytes())
}

pub fn encode_paste(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_keys_legacy_and_kitty() {
        assert_eq!(encode_key("j", 0).unwrap(), b"j");
        assert_eq!(encode_key("Esc", 0).unwrap(), b"\x1b");
        assert_eq!(encode_key("Esc", 1).unwrap(), b"\x1b[27u");
        assert_eq!(encode_key("Ctrl+d", 0).unwrap(), vec![4]);
        assert_eq!(encode_key("Ctrl+d", 1).unwrap(), b"\x1b[100;5u");
        assert_eq!(encode_key("Shift+Tab", 0).unwrap(), b"\x1b[Z");
        assert_eq!(encode_key("Shift+Tab", 1).unwrap(), b"\x1b[9;2u");
    }

    #[test]
    fn encodes_sgr_mouse() {
        assert_eq!(
            encode_mouse("down", 0, 120, 40).unwrap(),
            b"\x1b[<0;120;40M"
        );
        assert_eq!(encode_mouse("up", 0, 120, 40).unwrap(), b"\x1b[<0;120;40m");
        assert_eq!(
            encode_mouse("wheel_down", 0, 50, 50).unwrap(),
            b"\x1b[<65;50;50M"
        );
    }
}
