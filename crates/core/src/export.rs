//! List export (LIST-16, Taiga v2 `media/anime_list_export.cpp`).

use crate::enums::{ListGroup, ListStatus};

/// One exported entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportItem {
    pub title: String,
    pub status: ListStatus,
    pub progress: u32,
    pub total: Option<u32>,
}

/// `animelist_<epoch>.md`.
pub fn markdown_file_name(epoch_secs: i64) -> String {
    format!("animelist_{epoch_secs}.md")
}

/// Markdown with a `# <Status>` heading per non-empty status group (Watching, Completed,
/// Paused, Dropped, Planning; rewatching counts as Watching) and `- Title (watched/total)`
/// lines sorted case-insensitively; an unknown total is `?`. Characters Markdown would
/// interpret at the start of a title are left as-is (titles are plain text in a list item).
pub fn list_markdown(items: &[ExportItem]) -> String {
    let mut sections = Vec::new();
    for group in ListGroup::ALL {
        let mut lines: Vec<(String, String)> = items
            .iter()
            .filter(|i| i.status.group() == group)
            .map(|i| {
                let total = i.total.map_or("?".to_string(), |t| t.to_string());
                (
                    i.title.to_lowercase(),
                    format!("- {} ({}/{total})", i.title.trim(), i.progress),
                )
            })
            .collect();
        if lines.is_empty() {
            continue;
        }
        lines.sort();
        let body: Vec<String> = lines.into_iter().map(|(_, l)| l).collect();
        sections.push(format!("# {}\n\n{}\n", group.name(), body.join("\n")));
    }
    sections.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, status: ListStatus, progress: u32, total: Option<u32>) -> ExportItem {
        ExportItem {
            title: title.into(),
            status,
            progress,
            total,
        }
    }

    #[test]
    fn markdown_layout() {
        let items = [
            item("banana", ListStatus::Current, 3, Some(12)),
            item("Apple", ListStatus::Repeating, 1, None),
            item("Zeta", ListStatus::Planning, 0, Some(24)),
            item("Done", ListStatus::Completed, 12, Some(12)),
        ];
        assert_eq!(
            list_markdown(&items),
            "# Watching\n\n- Apple (1/?)\n- banana (3/12)\n\n\
             # Completed\n\n- Done (12/12)\n\n\
             # Planning\n\n- Zeta (0/24)\n"
        );
        assert_eq!(list_markdown(&[]), "");
        assert_eq!(markdown_file_name(1700000000), "animelist_1700000000.md");
    }
}
