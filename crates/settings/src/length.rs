//! The length of the replay: how it reads in a sentence, where it lies on the
//! slider, and what people type for it.

/// The lengths with a label under the slider. They are at equal distances, so
/// that the usual lengths in the middle get enough room.
pub const STOPS: [(u32, &str); 9] = [
    (30, "30 s"),
    (60, "1 min"),
    (5 * 60, "5 min"),
    (10 * 60, "10 min"),
    (20 * 60, "20 min"),
    (30 * 60, "30 min"),
    (3600, "1 h"),
    (2 * 3600, "2 h"),
    (4 * 3600, "4 h"),
];
const LAST: usize = STOPS.len() - 1;
const MIN: u32 = STOPS[0].0;
const MAX: u32 = STOPS[LAST].0;
/// How close to a stop the slider jumps to it, as a share of the distance
/// between two of them.
const PULL: f32 = 0.06;

/// The slider and the arrow keys only give multiples of this, in seconds.
fn unit(seconds: u32) -> u32 {
    match seconds {
        0..60 => 10,
        60..1800 => 60,
        1800..3600 => 5 * 60,
        _ => 15 * 60,
    }
}

/// Position on the slider, 0..=1.
pub fn place(seconds: u32) -> f32 {
    let above = STOPS.iter().position(|s| s.0 >= seconds).unwrap_or(LAST).max(1);
    let (low, high) = (STOPS[above - 1].0, STOPS[above].0);
    let share = (seconds.clamp(low, high) - low) as f32 / (high - low) as f32;
    (above as f32 - 1.0 + share) / LAST as f32
}

/// The length at a position of the slider.
pub fn at(place: f32) -> u32 {
    let place = place.clamp(0.0, 1.0) * LAST as f32;
    if (place - place.round()).abs() < PULL {
        return STOPS[place.round() as usize].0;
    }
    let (low, high) = (STOPS[place as usize].0, STOPS[place as usize + 1].0);
    let exact = low as f32 + (high - low) as f32 * place.fract();
    let unit = unit(exact as u32) as f32;
    ((exact / unit).round() * unit) as u32
}

/// The next length for a press of an arrow key.
pub fn step(seconds: u32, up: bool) -> u32 {
    let next = if up {
        let unit = unit(seconds);
        (seconds / unit + 1) * unit
    } else {
        let unit = unit(seconds - 1);
        (seconds - 1) / unit * unit
    };
    next.clamp(MIN, MAX)
}

/// The end of the headline: an article and the length. Between one and two
/// hours it is in minutes, because people say "the last 90 minutes".
pub fn words(seconds: u32) -> (&'static str, String) {
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours, minutes, rest) {
        (0, 0, s) => ("os últimos", format!("{s} segundos")),
        (0, 1, 0) => ("o último", "minuto".into()),
        (0, m, 0) => ("os últimos", format!("{m} minutos")),
        (0, m, s) => ("os últimos", format!("{m} min {s} s")),
        (1, 0, _) => ("a última", "hora".into()),
        (h, 0, _) => ("as últimas", format!("{h} horas")),
        (1, m, _) => ("os últimos", format!("{} minutos", 60 + m)),
        (h, m, _) => ("as últimas", format!("{h} h {m} min")),
    }
}

/// The length without an article, such as "20 minutos".
pub fn name(seconds: u32) -> String {
    match seconds {
        60 => "1 minuto".into(),
        3600 => "1 hora".into(),
        _ => words(seconds).1,
    }
}

/// Reads "25", "25 min", "1h30", "1,5 h" or "90 s". A number without a unit
/// means minutes, or seconds if it comes after minutes.
pub fn parse(text: &str) -> Option<u32> {
    let text = text.trim().to_lowercase().replace(',', ".").replace(" e ", " ");
    let mut left = text.as_str();
    let (mut total, mut implied) = (0.0, 60.0);
    while !left.is_empty() {
        let end = left.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(left.len());
        let number: f64 = left[..end].parse().ok()?;
        left = left[end..].trim_start();
        let end = left.find(|c: char| !c.is_alphabetic()).unwrap_or(left.len());
        let size = match &left[..end] {
            "" if implied >= 1.0 => implied,
            "h" | "hora" | "horas" => 3600.0,
            "m" | "min" | "minuto" | "minutos" => 60.0,
            "s" | "seg" | "segundo" | "segundos" => 1.0,
            _ => return None,
        };
        left = left[end..].trim_start();
        total += number * size;
        implied = size / 60.0;
    }
    (total > 0.0).then(|| (total.round() as u32).clamp(MIN, MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stop_is_found_again() {
        for (i, (seconds, _)) in STOPS.iter().enumerate() {
            assert_eq!(place(*seconds), i as f32 / LAST as f32);
            assert_eq!(at(place(*seconds)), *seconds);
        }
        assert_eq!((at(-1.0), at(2.0)), (MIN, MAX));
        assert_eq!((place(10), place(99_999)), (0.0, 1.0));
    }

    #[test]
    fn the_slider_moves_in_round_numbers() {
        let mut last = 0;
        for i in 0..=1000 {
            let seconds = at(i as f32 / 1000.0);
            assert!(seconds >= last && seconds.is_multiple_of(unit(seconds)), "{seconds}");
            last = seconds;
        }
    }

    #[test]
    fn arrow_keys_reach_both_ends() {
        let walk = |mut at: u32, up| {
            (0..200).for_each(|_| at = step(at, up));
            at
        };
        assert_eq!((walk(MIN, true), walk(MAX, false)), (MAX, MIN));
        assert_eq!((step(1200, true), step(1800, false), step(1800, true)), (1260, 1740, 2100));
    }

    #[test]
    fn reads_what_people_type() {
        for (text, seconds) in [
            ("25", 1500),
            ("25 min", 1500),
            ("1h30", 5400),
            ("1 h 30 min", 5400),
            ("1 hora e 30 minutos", 5400),
            ("1,5 h", 5400),
            ("90 s", 90),
            ("2 minutos", 120),
            ("1min30", 90),
            ("5 s", 30),
            ("9999", 14400),
        ] {
            assert_eq!(parse(text), Some(seconds), "{text}");
        }
        for text in ["", "abc", "0", "min", "1 dia", "30s5", "-3"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn typing_starts_with_words_that_can_be_read() {
        for seconds in [30, 90, 60, 1200, 3600, 5400, 7200, 9000] {
            assert_eq!(parse(&name(seconds)), Some(seconds));
        }
    }
}
