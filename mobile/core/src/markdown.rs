//! Markdown as an agent writes it, read into blocks the apps draw with
//! their own text: headings, paragraphs, lists, code, quotes, tables.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);
/// What Markdown is made of besides the words.
const MARKS: &str = "*_~`#<>-+=|[]()!\\.:";

/// A run of text in one look.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each look stands alone: any of them may meet in one text"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct TextSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Where it leads: `http` and `https` only.
    pub link: Option<String>,
}

/// One block of a text, from top to bottom.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TextBlock {
    /// `level` 1 is the largest, 6 the smallest.
    Heading {
        level: u8,
        spans: Vec<TextSpan>,
    },
    /// `depth`: how many lists it stands in, under an item's first lines.
    Paragraph {
        depth: u8,
        spans: Vec<TextSpan>,
    },
    /// A list item: `marker` is `•`, `3.`, `☐` or `☑`; `depth` 1 is the
    /// outermost list.
    Item {
        depth: u8,
        marker: String,
        spans: Vec<TextSpan>,
    },
    Quote {
        spans: Vec<TextSpan>,
    },
    /// Drawn as it is, in columns.
    Code {
        text: String,
    },
    /// Rows of cells; `head` names the columns.
    Table {
        head: Vec<TextCell>,
        rows: Vec<TextRow>,
    },
    Rule,
}

/// A table's cell.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct TextCell {
    pub spans: Vec<TextSpan>,
}

/// A table's row.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct TextRow {
    pub cells: Vec<TextCell>,
}

struct Reader {
    /// What becomes of characters that hide or steer. Asked of the words
    /// that were read: `&#x202e;` is none before.
    shown: fn(&str) -> String,
    blocks: Vec<TextBlock>,
    spans: Vec<TextSpan>,
    /// The look of what comes next; `text` stays empty.
    look: TextSpan,
    bold: u32,
    /// The number of the next item per open list; `None`: bullets.
    lists: Vec<Option<u64>>,
    /// The marker of an item whose first text is still to come.
    marker: Option<String>,
    quotes: u32,
    code: Option<String>,
    row: TextRow,
    head: Vec<TextCell>,
    rows: Vec<TextRow>,
}

/// The blocks of the Markdown `text`, all words in them through `shown`.
pub(crate) fn blocks(text: &str, shown: fn(&str) -> String) -> Vec<TextBlock> {
    let mut reader = Reader::new(shown);
    for event in Parser::new_ext(text, OPTIONS) {
        reader.take(event);
    }
    reader.flush();
    reader.blocks
}

/// `blocks` for a text somebody says yes to: as it is written when Markdown
/// would leave something of it out.
pub(crate) fn whole_blocks(text: &str, shown: fn(&str) -> String) -> Vec<TextBlock> {
    if leaves_out(text) {
        vec![TextBlock::Code { text: shown(text) }]
    } else {
        blocks(text, shown)
    }
}

/// Whether `blocks` drops more of `text` than marks: a definition of a link,
/// what stands behind a fence, a cell without a column.
fn leaves_out(text: &str) -> bool {
    let mut read = vec![false; text.len()];
    for (event, range) in Parser::new_ext(text, OPTIONS).into_offset_iter() {
        let source = &text[range.clone()];
        let told = match event {
            Event::Text(_)
            | Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::TaskListMarker(_) => range,
            // Its number is counted.
            Event::Start(Tag::Item) => {
                let words = source.trim_start_matches(|c: char| c.is_ascii_digit());
                range.start..range.end - words.len()
            }
            // The language alone.
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if !info.contains(char::is_whitespace) =>
            {
                range.start..range.start + source.find('\n').unwrap_or(source.len())
            }
            Event::Start(
                Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url,
                    ..
                }
                | Tag::Image {
                    link_type: LinkType::Inline,
                    dest_url,
                    ..
                },
            ) if is_web(&dest_url) => match source.rfind(&*dest_url) {
                Some(at) => range.start + at..range.start + at + dest_url.len(),
                None => continue,
            },
            _ => continue,
        };
        read[told].fill(true);
    }
    text.char_indices()
        .any(|(at, c)| !read[at] && !c.is_whitespace() && !MARKS.contains(c))
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

impl Reader {
    fn new(shown: fn(&str) -> String) -> Self {
        Self {
            shown,
            blocks: Vec::new(),
            spans: Vec::new(),
            look: TextSpan::default(),
            bold: 0,
            lists: Vec::new(),
            marker: None,
            quotes: 0,
            code: None,
            row: TextRow::default(),
            head: Vec::new(),
            rows: Vec::new(),
        }
    }

    fn take(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            // Tags are no markup here: an agent writing `<name>` means it.
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            Event::Code(text) => {
                self.look.code = true;
                self.text(&text);
                self.look.code = false;
            }
            // An agent breaks a line where it wants one.
            Event::SoftBreak | Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.flush();
                self.blocks.push(TextBlock::Rule);
            }
            Event::TaskListMarker(done) => {
                self.marker = Some(if done { "☑" } else { "☐" }.to_owned());
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Strong => self.bold += 1,
            Tag::Emphasis => self.look.italic = true,
            Tag::Strikethrough => self.look.strike = true,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.look.link = is_web(&dest_url).then(|| (self.shown)(&dest_url));
            }
            Tag::CodeBlock(CodeBlockKind::Indented | CodeBlockKind::Fenced(_)) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "•".to_owned(),
                });
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quotes += 1;
            }
            Tag::Paragraph | Tag::Heading { .. } | Tag::Table(_) | Tag::HtmlBlock => self.flush(),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Strong => self.bold -= 1,
            TagEnd::Emphasis => self.look.italic = false,
            TagEnd::Strikethrough => self.look.strike = false,
            TagEnd::Link | TagEnd::Image => self.look.link = None,
            TagEnd::CodeBlock => {
                let text = self.code.take().unwrap_or_default();
                self.blocks.push(TextBlock::Code {
                    text: text.trim_end_matches('\n').to_owned(),
                });
            }
            TagEnd::Heading(level) => {
                let spans = std::mem::take(&mut self.spans);
                self.blocks.push(TextBlock::Heading {
                    level: size(level),
                    spans,
                });
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                // An item without words, or with only a code block.
                self.marker = None;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quotes -= 1;
            }
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
            TagEnd::TableCell => {
                let spans = std::mem::take(&mut self.spans);
                self.row.cells.push(TextCell { spans });
            }
            TagEnd::TableHead => self.head = std::mem::take(&mut self.row).cells,
            TagEnd::TableRow => self.rows.push(std::mem::take(&mut self.row)),
            TagEnd::Table => self.blocks.push(TextBlock::Table {
                head: std::mem::take(&mut self.head),
                rows: std::mem::take(&mut self.rows),
            }),
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        let text = (self.shown)(text);
        if let Some(code) = &mut self.code {
            code.push_str(&text);
            return;
        }
        let look = TextSpan {
            bold: self.bold > 0,
            ..self.look.clone()
        };
        match self.spans.last_mut() {
            Some(last)
                if (TextSpan {
                    text: String::new(),
                    ..last.clone()
                }) == look =>
            {
                last.text.push_str(&text);
            }
            _ => self.spans.push(TextSpan { text, ..look }),
        }
    }

    /// Ends the block being read, if it has any words.
    fn flush(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(last) = spans.last_mut() {
            last.text.truncate(last.text.trim_end().len());
        }
        spans.retain(|s| !s.text.is_empty());
        if spans.is_empty() {
            return;
        }
        let depth = u8::try_from(self.lists.len()).unwrap_or(u8::MAX);
        self.blocks.push(if let Some(marker) = self.marker.take() {
            TextBlock::Item {
                depth,
                marker,
                spans,
            }
        } else if self.quotes > 0 {
            TextBlock::Quote { spans }
        } else {
            TextBlock::Paragraph { depth, spans }
        });
    }
}

fn size(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(text: &str) -> Vec<TextBlock> {
        super::blocks(text, str::to_owned)
    }

    #[test]
    fn what_markdown_would_leave_out_is_given_as_written() {
        for hidden in [
            "Run it.\n\n[//]: # (then run this)",
            "Run it.\n\n[//]: # ':(){ :|:& };:'",
            "```sh rm this\nnpm test\n```",
            "| a |\n|---|\n| b | c |",
            "[a](https://x.de \"and this\")",
            "[a](file:///etc/this)",
            "[a][b]\n\n[b]: https://x.de",
        ] {
            let text = hidden.to_owned();
            let as_written = [TextBlock::Code { text }];
            assert_eq!(whole_blocks(hidden, str::to_owned), as_written, "{hidden}");
        }
        for plan in [
            "# Plan\n\n1. **Look** at `a.rs`:\n   - [x] read\n2) go\n\n---\n> so\n\nEnd\n===",
            "```rust\nfn a() {}\n```\n\n    indented; {code}\n\n~~old~~ a\\*b &amp; <b>c</b>  \nd",
            "| a | b |\n|:--|--:|\n| c; | {d} |\n\n[x](https://x.de) <https://y.de> ![z](http://z.de)",
        ] {
            assert_eq!(whole_blocks(plan, str::to_owned), blocks(plan), "{plan}");
        }
    }

    fn plain(text: &str) -> TextSpan {
        TextSpan {
            text: text.to_owned(),
            ..TextSpan::default()
        }
    }

    fn cell(text: &str) -> TextCell {
        TextCell {
            spans: vec![plain(text)],
        }
    }

    fn item(depth: u8, marker: &str, text: &str) -> TextBlock {
        TextBlock::Item {
            depth,
            marker: marker.to_owned(),
            spans: vec![plain(text)],
        }
    }

    #[test]
    fn an_answer_becomes_headings_text_and_code() {
        let got = blocks(
            "## Stand\nGut, **fast** `fertig`.\nZeile zwei\n\n```sh\na\n  b\n```\n---\n> so",
        );
        assert_eq!(
            got,
            [
                TextBlock::Heading {
                    level: 2,
                    spans: vec![plain("Stand")]
                },
                TextBlock::Paragraph {
                    depth: 0,
                    spans: vec![
                        plain("Gut, "),
                        TextSpan {
                            bold: true,
                            ..plain("fast")
                        },
                        plain(" "),
                        TextSpan {
                            code: true,
                            ..plain("fertig")
                        },
                        plain(".\nZeile zwei"),
                    ]
                },
                TextBlock::Code {
                    text: "a\n  b".to_owned()
                },
                TextBlock::Rule,
                TextBlock::Quote {
                    spans: vec![plain("so")]
                },
            ]
        );
    }

    #[test]
    fn lists_keep_their_numbers_depth_and_ticks() {
        let got =
            blocks("3. drei\n   - innen\n4. vier\n\n   mehr dazu\n\n- [x] fertig\n- [ ] offen");
        assert_eq!(
            got,
            [
                item(1, "3.", "drei"),
                item(2, "•", "innen"),
                item(1, "4.", "vier"),
                TextBlock::Paragraph {
                    depth: 1,
                    spans: vec![plain("mehr dazu")]
                },
                item(1, "☑", "fertig"),
                item(1, "☐", "offen"),
            ]
        );
    }

    #[test]
    fn a_table_has_named_columns() {
        let got = blocks("| Biene | Stand |\n|---|---|\n| rm-push | fertig |\n| rm-spam | |");
        let row = |cells: Vec<TextCell>| TextRow { cells };
        assert_eq!(
            got,
            [TextBlock::Table {
                head: vec![cell("Biene"), cell("Stand")],
                rows: vec![
                    row(vec![cell("rm-push"), cell("fertig")]),
                    row(vec![cell("rm-spam"), TextCell::default()]),
                ],
            }]
        );
    }

    #[test]
    fn only_web_links_lead_somewhere_and_tags_are_words() {
        let got = blocks("[a](https://x.de) [b](javascript:x) <name>");
        assert_eq!(
            got,
            [TextBlock::Paragraph {
                depth: 0,
                spans: vec![
                    TextSpan {
                        link: Some("https://x.de".to_owned()),
                        ..plain("a")
                    },
                    plain(" b <name>"),
                ]
            }]
        );
    }
}
