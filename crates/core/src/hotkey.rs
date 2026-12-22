//! Hotkeys as readable text, such as `Alt+F10` or `Ctrl+Shift+S`.

/// Modifier bits as `RegisterHotKey` expects them.
pub const ALT: u32 = 1;
pub const CTRL: u32 = 2;
pub const SHIFT: u32 = 4;
pub const WIN: u32 = 8;

const MODIFIERS: [(&str, u32); 4] = [("Ctrl", CTRL), ("Alt", ALT), ("Shift", SHIFT), ("Win", WIN)];

/// Keys with a name of their own and their virtual key codes.
const NAMED: [(&str, u32); 30] = [
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2c),
    ("Insert", 0x2d),
    ("Delete", 0x2e),
    ("Pause", 0x13),
    ("ScrollLock", 0x91),
    ("Num0", 0x60),
    ("Num1", 0x61),
    ("Num2", 0x62),
    ("Num3", 0x63),
    ("Num4", 0x64),
    ("Num5", 0x65),
    ("Num6", 0x66),
    ("Num7", 0x67),
    ("Num8", 0x68),
    ("Num9", 0x69),
    ("NumMultiply", 0x6a),
    ("NumPlus", 0x6b),
    ("NumMinus", 0x6d),
    ("NumDecimal", 0x6e),
    ("NumDivide", 0x6f),
    ("Backspace", 0x08),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub modifiers: u32,
    /// Virtual key code.
    pub key: u32,
}

impl Hotkey {
    /// Reads a hotkey. Returns `None` for empty or unknown text.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = key_code(parts.pop()?)?;
        let mut modifiers = 0;
        for part in parts {
            modifiers |= MODIFIERS.iter().find(|m| m.0.eq_ignore_ascii_case(part))?.1;
        }
        Some(Self { modifiers, key })
    }

    /// Whether the key could be pressed by accident while playing or typing.
    pub fn is_risky(self) -> bool {
        let function = (0x70..=0x87).contains(&self.key);
        let special = matches!(self.key, 0x13 | 0x2c | 0x91);
        self.modifiers & !SHIFT == 0 && !function && !special
    }
}

fn key_code(name: &str) -> Option<u32> {
    if let [byte] = name.as_bytes()
        && byte.is_ascii_alphanumeric()
    {
        return Some(byte.to_ascii_uppercase() as u32);
    }
    if let Some(number) = name.strip_prefix(['F', 'f'])
        && let Ok(number @ 1..=24) = number.parse::<u32>()
    {
        return Some(0x6f + number);
    }
    NAMED.iter().find(|k| k.0.eq_ignore_ascii_case(name)).map(|k| k.1)
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (name, bit) in MODIFIERS {
            if self.modifiers & bit != 0 {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            0x70..=0x87 => write!(f, "F{}", self.key - 0x6f),
            key => match NAMED.iter().find(|k| k.1 == key) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "{}", char::from_u32(key).unwrap_or('?')),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips() {
        for text in ["Alt+F10", "Ctrl+Shift+S", "Alt+X", "F24", "Ctrl+Alt+Shift+Win+Num5", "Pause"]
        {
            assert_eq!(Hotkey::parse(text).unwrap().to_string(), text);
        }
        let key = Hotkey::parse(" alt + x ").unwrap();
        assert_eq!((key.modifiers, key.key), (ALT, 0x58));
    }

    #[test]
    fn nonsense_is_refused() {
        for text in ["", "+", "Alt+", "Alt", "Foo+X", "F0", "F25", "é", "Alt+Ctrl"] {
            assert_eq!(Hotkey::parse(text), None, "{text}");
        }
    }

    #[test]
    fn plain_letters_are_risky() {
        assert!(Hotkey::parse("X").unwrap().is_risky());
        assert!(Hotkey::parse("Shift+X").unwrap().is_risky());
        assert!(!Hotkey::parse("Alt+X").unwrap().is_risky());
        assert!(!Hotkey::parse("F9").unwrap().is_risky());
    }
}
