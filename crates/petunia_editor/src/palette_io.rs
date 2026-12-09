//! Reading and writing palette files: GIMP/Aseprite `.gpl` and a small JSON format.
//!
//! JSON written: `{ "name": "...", "colors": ["#rrggbb", "#rrggbbaa", ...] }`, with an entry
//! `{ "color": "#rrggbb", "name": "Skin" }` for named colours. Reading accepts that, a bare array
//! of hex strings (Lospec style) and `[r, g, b, a]` arrays. `.gpl` has no alpha: colours are
//! written opaque and read as opaque.

use petunia_core::doc::{Palette, PaletteEntry};
use petunia_paint::{format_hex, parse_hex};
use serde_json::{Value, json};

/// Most colours a palette file may hold (a damaged file must not allocate without bound).
pub const MAX_COLORS: usize = 4096;

/// Which text format a path names (`.gpl` or `.json`), by extension.
pub fn kind_of(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "gpl" => Some("gpl"),
        "json" => Some("json"),
        _ => None,
    }
}

pub fn to_gpl(p: &Palette) -> String {
    let mut s = String::from("GIMP Palette\n");
    s.push_str(&format!("Name: {}\n", p.name.replace('\n', " ")));
    s.push_str("Columns: 8\n#\n");
    for e in &p.entries {
        let [r, g, b, _] = e.color;
        let name = e.name.clone().unwrap_or_else(|| format_hex([r, g, b, 255]));
        s.push_str(&format!("{r:3} {g:3} {b:3} {}\n", name.replace('\n', " ")));
    }
    s
}

pub fn from_gpl(text: &str) -> Result<Palette, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("GIMP Palette") {
        return Err("not a GIMP palette (.gpl) file".into());
    }
    let mut p = Palette::default();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(n) = line.strip_prefix("Name:") {
            p.name = n.trim().to_string();
            continue;
        }
        if line.starts_with("Columns:") {
            continue;
        }
        let mut it = line.split_whitespace();
        let mut ch = [0u8; 3];
        for c in &mut ch {
            *c = it
                .next()
                .and_then(|t| t.parse::<u16>().ok())
                .filter(|v| *v <= 255)
                .ok_or_else(|| format!("bad colour line {line:?}"))? as u8;
        }
        let name = it.collect::<Vec<_>>().join(" ");
        if p.entries.len() >= MAX_COLORS {
            return Err(format!("more than {MAX_COLORS} colours"));
        }
        // A name that is just the colour's hex is the writer's placeholder.
        let name = (!name.is_empty() && !name.starts_with('#')).then_some(name);
        p.entries.push(PaletteEntry {
            color: [ch[0], ch[1], ch[2], 255],
            name,
        });
    }
    Ok(p)
}

pub fn to_json(p: &Palette) -> String {
    let colors: Vec<Value> = p
        .entries
        .iter()
        .map(|e| match &e.name {
            Some(n) => json!({ "color": format_hex(e.color), "name": n }),
            None => json!(format_hex(e.color)),
        })
        .collect();
    let mut s = serde_json::to_string_pretty(&json!({ "name": p.name, "colors": colors }))
        .unwrap_or_default();
    s.push('\n');
    s
}

fn color_of(v: &Value) -> Option<[u8; 4]> {
    match v {
        Value::String(s) => parse_hex(s),
        Value::Array(a) if a.len() == 3 || a.len() == 4 => {
            let mut c = [0, 0, 0, 255];
            for (i, x) in a.iter().enumerate() {
                c[i] = u8::try_from(x.as_u64()?).ok()?;
            }
            Some(c)
        }
        _ => None,
    }
}

pub fn from_json(text: &str) -> Result<Palette, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let (name, list) = match &v {
        Value::Array(a) => (String::new(), a),
        Value::Object(o) => {
            let name = o
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let list = o
                .get("colors")
                .or_else(|| o.get("entries"))
                .and_then(Value::as_array)
                .ok_or("expected a \"colors\" array")?;
            (name, list)
        }
        _ => return Err("expected an object or an array of colours".into()),
    };
    if list.len() > MAX_COLORS {
        return Err(format!("more than {MAX_COLORS} colours"));
    }
    let mut p = Palette {
        name,
        entries: Vec::new(),
    };
    for item in list {
        let (color, name) = match item {
            Value::Object(o) => (
                o.get("color").and_then(color_of),
                o.get("name").and_then(Value::as_str).map(str::to_string),
            ),
            other => (color_of(other), None),
        };
        let color = color.ok_or_else(|| format!("bad colour {item}"))?;
        p.entries.push(PaletteEntry { color, name });
    }
    Ok(p)
}

/// Parse by file extension; `fallback_name` names palettes whose file has no name.
pub fn read_palette(path: &str, text: &str, fallback_name: &str) -> Result<Palette, String> {
    let mut p = match kind_of(path) {
        Some("gpl") => from_gpl(text)?,
        Some("json") => from_json(text)?,
        _ => return Err("palette files are .gpl or .json".into()),
    };
    if p.name.trim().is_empty() {
        p.name = fallback_name.to_string();
    }
    Ok(p)
}

pub fn write_palette(path: &str, p: &Palette) -> Result<String, String> {
    match kind_of(path) {
        Some("gpl") => Ok(to_gpl(p)),
        Some("json") => Ok(to_json(p)),
        _ => Err("palette files are .gpl or .json".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Palette {
        Palette {
            name: "Sunset".into(),
            entries: vec![
                PaletteEntry {
                    color: [255, 0, 0, 255],
                    name: Some("Red".into()),
                },
                PaletteEntry {
                    color: [1, 2, 3, 255],
                    name: None,
                },
            ],
        }
    }

    #[test]
    fn gpl_round_trip() {
        let p = sample();
        let back = from_gpl(&to_gpl(&p)).unwrap();
        assert_eq!(back, p);
        assert!(from_gpl("nope").is_err());
        assert!(from_gpl("GIMP Palette\n300 0 0 x\n").is_err());
    }

    #[test]
    fn json_round_trip_and_alternative_shapes() {
        let mut p = sample();
        p.entries.push(PaletteEntry {
            color: [9, 9, 9, 128],
            name: None,
        });
        assert_eq!(from_json(&to_json(&p)).unwrap(), p);
        let bare = from_json(r##"["#ff0000", [0, 255, 0], "00f"]"##);
        assert!(bare.is_ok(), "{bare:?}");
        let colors: Vec<_> = bare.unwrap().entries.iter().map(|e| e.color).collect();
        assert_eq!(colors[0], [255, 0, 0, 255]);
        assert_eq!(colors[1], [0, 255, 0, 255]);
        assert!(from_json("{}").is_err());
        assert!(from_json("[1000]").is_err());
    }

    #[test]
    fn dispatch_by_extension() {
        assert_eq!(kind_of("a/b.GPL"), Some("gpl"));
        assert_eq!(kind_of("x.png"), None);
        let text = write_palette("x.json", &sample()).unwrap();
        assert_eq!(read_palette("x.json", &text, "fb").unwrap(), sample());
        assert_eq!(
            read_palette("y.gpl", "GIMP Palette\n1 2 3\n", "fb")
                .unwrap()
                .name,
            "fb"
        );
    }
}
