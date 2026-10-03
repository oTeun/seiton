//! Recognition notification text (NP-13, SET-ADV-02): `%title%`, `%episode%`, `%total%`,
//! `%group%`, `%resolution%` and `%file%` in the user's format string are replaced. Unknown
//! variables stay as written.

/// Values for the variables of a notification.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotifyVars {
    pub title: String,
    pub episode: String,
    pub total: String,
    pub group: String,
    pub resolution: String,
    pub file: String,
}

/// Fill `format`; an empty result falls back to "title episode".
pub fn format_notification(format: &str, v: &NotifyVars) -> String {
    let mut out = String::with_capacity(format.len() + v.title.len());
    let mut rest = format;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let name = &after[..end];
                let value = match name.to_ascii_lowercase().as_str() {
                    "title" => Some(&v.title),
                    "episode" => Some(&v.episode),
                    "total" => Some(&v.total),
                    "group" => Some(&v.group),
                    "resolution" => Some(&v.resolution),
                    "file" => Some(&v.file),
                    _ => None,
                };
                match value {
                    Some(val) => {
                        out.push_str(val);
                        rest = &after[end + 1..];
                    }
                    None => {
                        out.push('%');
                        rest = after;
                    }
                }
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    let out = out.trim().to_string();
    if out.is_empty() {
        format!("{} {}", v.title, v.episode).trim().to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let v = NotifyVars {
            title: "Frieren".into(),
            episode: "5".into(),
            total: "28".into(),
            group: "SubsPlease".into(),
            ..Default::default()
        };
        assert_eq!(
            format_notification("%title% · Episode %episode%/%total% [%GROUP%]", &v),
            "Frieren · Episode 5/28 [SubsPlease]"
        );
        assert_eq!(format_notification("100% %title%", &v), "100% Frieren");
        assert_eq!(format_notification("%nope% %title", &v), "%nope% %title");
        assert_eq!(format_notification("  ", &v), "Frieren 5");
    }
}
