/// Map non-text keys to xterm sequences. Ordinary text comes from the platform IME.
pub fn encode_key(
    key: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let mut bytes = match key {
        "enter" | "return" => vec![b'\r'],
        "backspace" => vec![if ctrl { 8 } else { 127 }],
        "escape" => vec![27],
        "tab" if shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => vec![9],
        "up" | "down" | "left" | "right" | "home" | "end" | "f1" | "f2" | "f3" | "f4" => {
            let code = match key {
                "up" => 'A',
                "down" => 'B',
                "right" => 'C',
                "left" => 'D',
                "home" => 'H',
                "end" => 'F',
                "f1" => 'P',
                "f2" => 'Q',
                "f3" => 'R',
                _ => 'S',
            };
            return Some(
                if modifier > 1 {
                    format!("\x1b[1;{modifier}{code}")
                } else {
                    format!(
                        "\x1b{}{code}",
                        if app_cursor || key.starts_with('f') {
                            'O'
                        } else {
                            '['
                        }
                    )
                }
                .into_bytes(),
            );
        }
        "insert" | "delete" | "pageup" | "pagedown" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10"
        | "f11" | "f12" => {
            let n = match key {
                "insert" => 2,
                "delete" => 3,
                "pageup" => 5,
                "pagedown" => 6,
                "f5" => 15,
                "f6" => 17,
                "f7" => 18,
                "f8" => 19,
                "f9" => 20,
                "f10" => 21,
                "f11" => 23,
                _ => 24,
            };
            return Some(
                if modifier > 1 {
                    format!("\x1b[{n};{modifier}~")
                } else {
                    format!("\x1b[{n}~")
                }
                .into_bytes(),
            );
        }
        "space" if ctrl => vec![0],
        _ if ctrl && key.len() == 1 => {
            let ch = key.as_bytes()[0].to_ascii_uppercase();
            match ch {
                b'@'..=b'_' => vec![ch & 31],
                b'/' => vec![31],
                _ => return None,
            }
        }
        _ if alt && key.len() == 1 => key.as_bytes().to_vec(),
        _ => return None,
    };
    if alt {
        bytes.insert(0, 27);
    }
    Some(bytes)
}

#[test]
fn control_and_application_keys_are_sent_to_the_shell() {
    assert_eq!(encode_key("k", true, false, false, false).unwrap(), [11]);
    assert_eq!(encode_key("c", true, false, false, false).unwrap(), [3]);
    assert_eq!(
        encode_key("up", false, false, false, true).unwrap(),
        b"\x1bOA"
    );
    assert_eq!(
        encode_key("left", true, false, false, false).unwrap(),
        b"\x1b[1;5D"
    );
    assert_eq!(encode_key("x", false, false, false, false), None);
}
