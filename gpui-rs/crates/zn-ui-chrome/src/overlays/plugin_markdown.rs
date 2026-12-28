//! The Markdown a plugin's `rich-text` node can show: headings, lists, quotes, code, emphasis and
//! links. Everything else stays as it was written. Nothing in it is ever loaded or run.

use std::ops::Range;

/// What a piece of text looks like.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Look {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlockKind {
    Paragraph,
    /// 1 is the largest.
    Heading(u8),
    Item { depth: usize },
    Quote,
    Code,
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub kind: BlockKind,
    /// The bullet or number in front of a list item.
    pub marker: String,
    pub text: String,
    /// Pieces of `text` that do not look plain, in order and without overlap.
    pub looks: Vec<(Range<usize>, Look)>,
}

impl Block {
    fn new(kind: BlockKind, marker: &str, source: &str) -> Self {
        let mut block = Self {
            kind,
            marker: marker.to_owned(),
            text: String::new(),
            looks: Vec::new(),
        };
        block.inline(source, &Look::default());
        block
    }

    fn push(&mut self, text: &str, look: &Look) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        if *look != Look::default() {
            self.looks.push((start..self.text.len(), look.clone()));
        }
    }

    /// Adds `source` with its emphasis, code and links taken apart.
    fn inline(&mut self, source: &str, look: &Look) {
        let mut plain = 0;
        let mut at = 0;
        while let Some(c) = source[at..].chars().next() {
            let rest = &source[at..];
            let before = source[..at].chars().next_back();
            // What the mark holds, how it looks, and where the text goes on.
            let marked: Option<(&str, Look, usize)> = match c {
                '\\' => {
                    let escaped = rest[1..].chars().next().filter(char::is_ascii_punctuation);
                    escaped.map(|_| (&rest[1..2], Look { code: look.code, ..look.clone() }, 2))
                }
                '`' => {
                    let ticks = rest.bytes().take_while(|b| *b == b'`').count();
                    rest[ticks..].find(&rest[..ticks]).map(|end| {
                        let inner = &rest[ticks..ticks + end];
                        (inner, Look { code: true, ..look.clone() }, ticks * 2 + end)
                    })
                }
                '*' | '_' => emphasis(rest, c, before).map(|(inner, marks)| {
                    let look = Look {
                        bold: look.bold || marks >= 2,
                        italic: look.italic || marks != 2,
                        ..look.clone()
                    };
                    (inner, look, inner.len() + marks * 2)
                }),
                '[' if look.link.is_none() => link(rest).map(|(inner, url, len)| {
                    (inner, Look { link: Some(url.to_owned()), ..look.clone() }, len)
                }),
                _ => None,
            };
            let Some((inner, inner_look, len)) = marked else {
                at += c.len_utf8();
                continue;
            };
            self.push(&source[plain..at], look);
            if inner_look.code || c == '\\' {
                self.push(inner, &inner_look);
            } else {
                self.inline(inner, &inner_look);
            }
            at += len;
            plain = at;
        }
        self.push(&source[plain..], look);
    }
}

/// `*text*`, `**text**` or `***text***` at the start of `rest`: the text and the number of marks.
fn emphasis(rest: &str, mark: char, before: Option<char>) -> Option<(&str, usize)> {
    // `snake_case` and `2 * 3` are not emphasis.
    if mark == '_' && before.is_some_and(char::is_alphanumeric) {
        return None;
    }
    let marks = rest.chars().take_while(|c| *c == mark).count();
    if marks > 3 {
        return None;
    }
    let body = &rest[marks..];
    if body.chars().next().is_none_or(char::is_whitespace) {
        return None;
    }
    let mut from = 0;
    while let Some(found) = body[from..].find(&rest[..marks]) {
        let end = from + found;
        let run = body[end..].chars().take_while(|c| *c == mark).count();
        let after = body[end + run..].chars().next();
        // Of three marks, the first ones close what was opened inside: `**a *b***`.
        let inside = if run == 3 { 3 - marks } else { 0 };
        let closes = run == marks + inside
            && !body[..end].ends_with(char::is_whitespace)
            && !(mark == '_' && after.is_some_and(char::is_alphanumeric));
        if closes {
            return Some((&body[..end + inside], marks));
        }
        from = end + run;
    }
    None
}

/// `[text](url)` at the start of `rest`: text, url and the length of it all.
fn link(rest: &str) -> Option<(&str, &str, usize)> {
    let close = rest.find("](")?;
    let text = &rest[1..close];
    if text.is_empty() || text.contains(['[', '\n']) {
        return None;
    }
    let url = &rest[close + 2..];
    let end = url.find(')')?;
    let target = &url[..end];
    (!target.is_empty() && !target.contains(char::is_whitespace))
        .then_some((text, target, close + 2 + end + 1))
}

/// The marker and the text of a list item line without its indent.
fn list_item(line: &str) -> Option<(String, &str)> {
    if let Some(text) = ["- ", "* ", "+ "].iter().find_map(|mark| line.strip_prefix(mark)) {
        return Some(("\u{2022}".to_owned(), text.trim_start()));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let text = line[digits..].strip_prefix(". ").or_else(|| line[digits..].strip_prefix(") "))?;
    (1..=9).contains(&digits).then(|| (format!("{}.", &line[..digits]), text.trim_start()))
}

/// Takes Markdown apart into the blocks to draw, top to bottom.
pub(super) fn blocks(source: &str) -> Vec<Block> {
    /// Lines that still belong together.
    struct Open {
        kind: BlockKind,
        marker: String,
        text: String,
    }
    fn close(open: &mut Option<Open>, out: &mut Vec<Block>) {
        if let Some(open) = open.take() {
            out.push(Block::new(open.kind, &open.marker, &open.text));
        }
    }

    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let text = line.trim();
        let indent = line.len() - line.trim_start().len();
        if let Some(fence) = ["```", "~~~"].iter().find(|fence| text.starts_with(**fence)) {
            close(&mut open, &mut out);
            // Without an end (an answer that is still coming in) the rest is code.
            let code: Vec<&str> =
                lines.by_ref().take_while(|line| !line.trim().starts_with(fence)).collect();
            out.push(Block {
                kind: BlockKind::Code,
                marker: String::new(),
                text: code.join("\n"),
                looks: Vec::new(),
            });
            continue;
        }
        if text.is_empty() {
            close(&mut open, &mut out);
            continue;
        }
        let hashes = text.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && text[hashes..].starts_with(' ') {
            close(&mut open, &mut out);
            let title = text[hashes..].trim().trim_end_matches('#').trim_end();
            out.push(Block::new(BlockKind::Heading(hashes as u8), "", title));
            continue;
        }
        let rule = |mark: char| text.chars().filter(|c| *c == mark).count() >= 3;
        if text.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '))
            && (rule('-') || rule('*') || rule('_'))
        {
            close(&mut open, &mut out);
            out.push(Block::new(BlockKind::Rule, "", ""));
            continue;
        }
        if let Some((marker, item)) = list_item(text) {
            close(&mut open, &mut out);
            let kind = BlockKind::Item { depth: (indent / 2).min(6) };
            open = Some(Open { kind, marker, text: item.to_owned() });
            continue;
        }
        let (kind, text) = match text.strip_prefix('>') {
            Some(quoted) => (BlockKind::Quote, quoted.trim_start()),
            None => (BlockKind::Paragraph, text),
        };
        match &mut open {
            // A line after a list item or a paragraph goes on with it.
            Some(before) if before.kind == kind || kind == BlockKind::Paragraph => {
                before.text.push(' ');
                before.text.push_str(text);
            }
            _ => {
                close(&mut open, &mut out);
                open = Some(Open { kind, marker: String::new(), text: text.to_owned() });
            }
        }
    }
    close(&mut open, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<(BlockKind, String)> {
        blocks(source).into_iter().map(|b| (b.kind, b.text)).collect()
    }

    fn looks(source: &str) -> Vec<(String, Look)> {
        let block = Block::new(BlockKind::Paragraph, "", source);
        block.looks.iter().map(|(at, look)| (block.text[at.clone()].to_owned(), look.clone())).collect()
    }

    #[test]
    fn blocks_are_told_apart() {
        use BlockKind::*;
        let source = "# Title #\nOne\ntwo\n\n- a\n  - b\n    more\n2. c\n> q\n---\n```rs\n# x\n\ny\n```\nend";
        assert_eq!(
            kinds(source),
            [
                (Heading(1), "Title".to_owned()),
                (Paragraph, "One two".to_owned()),
                (Item { depth: 0 }, "a".to_owned()),
                (Item { depth: 1 }, "b more".to_owned()),
                (Item { depth: 0 }, "c".to_owned()),
                (Quote, "q".to_owned()),
                (Rule, String::new()),
                (Code, "# x\n\ny".to_owned()),
                (Paragraph, "end".to_owned()),
            ]
        );
        let markers: Vec<String> = blocks("- a\n12. b").into_iter().map(|b| b.marker).collect();
        assert_eq!(markers, ["\u{2022}", "12."]);
    }

    #[test]
    fn emphasis_code_and_links_lose_their_marks() {
        let bold = Look { bold: true, ..Look::default() };
        let italic = Look { italic: true, ..Look::default() };
        assert_eq!(
            looks("a **b *c*** d `x*y*` [p. 3](page:3) \\*e"),
            [
                ("b ".to_owned(), bold.clone()),
                ("c".to_owned(), Look { italic: true, ..bold }),
                ("x*y*".to_owned(), Look { code: true, ..Look::default() }),
                ("p. 3".to_owned(), Look { link: Some("page:3".to_owned()), ..Look::default() }),
            ]
        );
        assert_eq!(looks("_\u{e9}t\u{e9}_"), [("\u{e9}t\u{e9}".to_owned(), italic)]);
    }

    #[test]
    fn text_that_only_resembles_markdown_stays() {
        for text in ["2 * 3 * 4", "snake_case_name", "a [b] c", "[b](", "**", "`x", "p<0.05 [1](a b)", "*x"] {
            let block = Block::new(BlockKind::Paragraph, "", text);
            assert_eq!((block.text.as_str(), block.looks.len()), (text, 0), "{text}");
        }
        assert!(blocks(" \n\n").is_empty());
    }

    /// An answer is drawn while it comes in, so it can stop anywhere.
    #[test]
    fn every_beginning_of_a_text_can_be_drawn() {
        let text = "# \u{dc}ber **fett _k\u{fc}rsiv_** [S. 3](page:3)\n```\ncode\n```\n- `\u{3b1}` \\* ***z***\n> \u{1f600}";
        for (end, _) in text.char_indices() {
            for block in blocks(&text[..end]) {
                let mut from = 0;
                for (at, _) in &block.looks {
                    assert!(at.start >= from && at.end > at.start && at.end <= block.text.len());
                    assert!(block.text.is_char_boundary(at.start) && block.text.is_char_boundary(at.end));
                    from = at.end;
                }
            }
        }
    }
}
