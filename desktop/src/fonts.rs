//! Which font draws a character that the window's own font lacks.
//!
//! Left to itself, GPUI on Linux tries every installed font, one after the
//! other, each time such a character is laid out, and the window stands still
//! meanwhile. It also takes the first font it finds, so a check mark comes as
//! a coloured picture wider than its cell. fontconfig knows at once which
//! font has what, and in which order the user wants them. So GPUI gets only
//! text that the font named with it has.
//!
//! Fonts are made ready away from the window's thread. Until then their
//! characters are left out, and a character no font has is a box.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gpui_kit::{Font, FontStyle, FontWeight, Pixels, SharedString, TextSystem, px};
use skrifa::{FontRef, MetadataProvider as _};

use crate::fontconfig;
use crate::runs::Face;

/// The window's own font, among the numbers of fonts.
pub const OWN: usize = 0;

/// The room a character has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Room {
    Cell,
    /// One cell, and nothing in the next: a sign may reach into it.
    CellAndBlank,
    /// Two cells of its own.
    Wide,
}

/// What draws one character, its combining marks included.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Written(Written),
    /// No font has it.
    Missing,
    /// Its font is not ready yet.
    Later,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    /// For `Fonts::face`.
    pub font: usize,
    /// How much smaller than the other text, to stay within its cells.
    pub scale: f32,
    /// Instead of what is in the cell, where a mark is in no font.
    pub text: Option<SharedString>,
}

impl Written {
    /// In the window's own font, as it is.
    pub const PLAIN: Self = Self {
        font: OWN,
        scale: 1.,
        text: None,
    };
}

/// The installed fonts, the one the user wants first at the front.
#[derive(Debug, Default)]
pub struct Installed(Vec<Family>);

#[derive(Debug)]
struct Family {
    name: SharedString,
    file: PathBuf,
    /// Of the font in a file with several.
    index: u32,
    /// The plainest face's distance from upright and regular.
    off: i32,
    coloured: bool,
    /// From, to (inclusive), in order.
    has: Vec<(u32, u32)>,
}

impl Family {
    fn has(&self, c: char) -> bool {
        let c = u32::from(c);
        let after = self.has.partition_point(|(from, _)| *from <= c);
        after > 0 && self.has[after - 1].1 >= c
    }
}

/// A font by its place among the installed ones, and which face of it.
type Place = (usize, Face);

/// What is known of a font someone asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Asked for, or being made ready.
    Wanted,
    Ready,
    /// GPUI does not take it.
    Useless,
}

/// What the painting asks which font to use.
pub struct Fonts {
    own: Font,
    size: Pixels,
    cell: Pixels,
    installed: Found,
    states: BTreeMap<Place, State>,
    /// GPUI has the fonts it does not take as they are.
    added: bool,
    /// Ordered fonts are being made ready. GPUI answers nothing else
    /// meanwhile, and whoever asks it stands still.
    making: bool,
    /// Chosen so far: by face and room, then by text.
    known: HashMap<(Face, Room), HashMap<String, Pick>>,
}

enum Found {
    NotYet,
    /// The system does not say. GPUI looks by itself.
    Never,
    These(Arc<Installed>),
}

/// Fonts to make ready.
#[derive(Debug)]
pub struct Order {
    installed: Arc<Installed>,
    wanted: Vec<Place>,
    /// Those GPUI does not take as they are come first, all of them.
    add: bool,
    /// What was made ready before, if GPUI is to forget everything.
    again: Option<Vec<Place>>,
}

/// How wide a font draws a character, `None` if it does not have it.
pub trait Draws {
    fn width(&self, font: &Font, size: Pixels, c: char) -> Option<Pixels>;
}

impl Draws for TextSystem {
    fn width(&self, font: &Font, size: Pixels, c: char) -> Option<Pixels> {
        let advance = self.advance(self.resolve_font(font), size, c);
        advance.ok().map(|advance| advance.width)
    }
}

impl Fonts {
    pub fn new(own: Font) -> Self {
        Self {
            own,
            size: px(0.),
            cell: px(0.),
            installed: Found::NotYet,
            states: BTreeMap::new(),
            added: false,
            making: false,
            known: HashMap::new(),
        }
    }

    /// What is installed, or `None` if the system does not say.
    pub fn found(&mut self, installed: Option<Installed>) {
        self.known.clear();
        self.installed = match installed {
            Some(installed) => Found::These(Arc::new(installed)),
            None => Found::Never,
        };
    }

    /// For text of `size` in cells `cell` wide.
    pub fn fit(&mut self, size: Pixels, cell: Pixels) {
        if (self.size, self.cell) != (size, cell) {
            (self.size, self.cell) = (size, cell);
            self.known.clear();
        }
    }

    /// Font `number`, as GPUI calls it.
    pub fn face(&self, number: usize, face: Face) -> Font {
        let family = match &self.installed {
            Found::These(installed) => number
                .checked_sub(1)
                .and_then(|number| installed.0.get(number)),
            Found::NotYet | Found::Never => None,
        };
        let family = family.map_or(&self.own.family, |family| &family.name);
        in_face(&self.own, family, face)
    }

    /// What draws the character `text`.
    pub fn pick(&mut self, text: &str, room: Room, face: Face, system: &impl Draws) -> Pick {
        // Every font for the cells has these, and they are nearly all of it.
        if text.is_ascii() {
            return Pick::Written(Written::PLAIN);
        }
        let installed = match &self.installed {
            Found::These(installed) => Arc::clone(installed),
            Found::Never => return Pick::Written(Written::PLAIN),
            // The own font's characters need not wait for the others. Its
            // pictures do: another font may have them in colour.
            Found::NotYet => {
                let font = self.face(OWN, face);
                let has = |c| system.width(&font, self.size, c).is_some();
                return if !is_picture(text, room == Room::Wide) && text.chars().all(has) {
                    Pick::Written(Written::PLAIN)
                } else {
                    Pick::Later
                };
            }
        };
        let known = self.known.get(&(face, room));
        if let Some(pick) = known.and_then(|known| known.get(text)) {
            return pick.clone();
        }
        if self.making {
            let own = installed.0.iter().find(|f| f.name == self.own.family);
            let has = own.is_some_and(|own| text.chars().all(|c| own.has(c)));
            return if has && !is_picture(text, room == Room::Wide) {
                Pick::Written(Written::PLAIN)
            } else {
                Pick::Later
            };
        }
        let pick = self.look(text, room, face, &installed, system);
        if pick != Pick::Later {
            let known = self.known.entry((face, room)).or_default();
            // Text is the session's: a flood of it must not stay forever.
            if known.len() >= MOST_KNOWN {
                known.clear();
            }
            known.insert(text.to_owned(), pick.clone());
        }
        pick
    }

    fn look(
        &mut self,
        text: &str,
        room: Room,
        face: Face,
        installed: &Installed,
        system: &impl Draws,
    ) -> Pick {
        let Some(base) = text.chars().next() else {
            return Pick::Missing;
        };
        // The fonts GPUI has are asked themselves, by face.
        let draws = |fonts: &Self, number: usize, c: char| {
            system.width(&fonts.face(number, face), fonts.size, c)
        };
        for (number, complete) in candidates(installed, text, is_picture(text, room == Room::Wide))
        {
            if let Some(at) = number.checked_sub(1) {
                match self.states.entry((at, face)).or_insert(State::Wanted) {
                    State::Useless => continue,
                    State::Ready => {}
                    State::Wanted => return Pick::Later,
                }
            }
            let Some(width) = draws(self, number, base) else {
                continue;
            };
            let has = |c| draws(self, number, c).is_some();
            let has_all = text.chars().all(|c| says_nothing(c) || has(c));
            if complete && !has_all {
                continue;
            }
            let cells = self.cell * if room == Room::Cell { 1. } else { 2. };
            return Pick::Written(Written {
                font: number,
                // The own font's signs may reach out, as in a terminal.
                scale: if number != OWN && width > cells {
                    cells / width
                } else {
                    1.
                },
                // For a single mark the font lacks, GPUI would go through
                // all fonts again.
                text: (!has_all).then(|| {
                    let kept = text.chars().filter(|c| says_nothing(*c) || has(*c));
                    kept.collect::<String>().into()
                }),
            });
        }
        Pick::Missing
    }

    /// The fonts to make ready next, if there are any. Until `ready` hears
    /// of them there are no others.
    pub fn order(&mut self) -> Option<Order> {
        if self.making {
            return None;
        }
        let Found::These(installed) = &self.installed else {
            return None;
        };
        let all = |state| {
            let here = self.states.iter().filter(move |(_, is)| **is == state);
            here.map(|(place, _)| *place)
        };
        let wanted: Vec<Place> = all(State::Wanted).take(AT_ONCE).collect();
        if wanted.is_empty() {
            return None;
        }
        let add = !self.added && wanted.iter().any(|(at, _)| !installed.0[*at].has('m'));
        let ready: Vec<Place> = all(State::Ready).collect();
        let full = ready.len() + wanted.len() > MOST_READY;
        let order = Order {
            installed: Arc::clone(installed),
            wanted,
            add,
            again: if full {
                Some(Vec::new())
            } else {
                add.then_some(ready)
            },
        };
        if full {
            // Who still needs one asks for it again.
            self.states.retain(|_, state| *state != State::Ready);
            self.known.clear();
        }
        self.added |= add;
        self.making = true;
        Some(order)
    }

    /// Which of the ordered fonts GPUI takes, as `make_ready` says.
    pub fn ready(&mut self, made: &[(Place, bool)]) {
        self.making = false;
        for (place, usable) in made {
            let state = if *usable {
                State::Ready
            } else {
                State::Useless
            };
            self.states.insert(*place, state);
        }
    }
}

/// How many fonts are made ready in one go: the characters of the next ones
/// wait for it.
const AT_ONCE: usize = 8;

/// How many fonts stay ready. At 256 GPUI forgets them all, and finds each
/// again in the middle of painting.
const MOST_READY: usize = 200;

/// The font `family` as `own` is otherwise.
fn in_face(own: &Font, family: &SharedString, face: Face) -> Font {
    Font {
        family: family.clone(),
        weight: if face.bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        },
        style: if face.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
        ..own.clone()
    }
}

/// How many characters are remembered.
const MOST_KNOWN: usize = 20_000;

/// The fonts to ask for `text`, best first, and whether one counts only if it
/// has all of it: one with the character but not its marks comes after those.
fn candidates(installed: &Installed, text: &str, picture: bool) -> Vec<(usize, bool)> {
    let having = |coloured: bool, complete: bool| {
        // Whether the own font has it, GPUI says.
        let own = (!coloured).then_some(OWN);
        let fit = (1..)
            .zip(&installed.0)
            .filter(move |(_, family)| {
                let mut chars = text.chars();
                family.coloured == coloured
                    && chars.next().is_some_and(|c| family.has(c))
                    && (!complete || chars.all(|c| says_nothing(c) || family.has(c)))
            })
            .map(|(number, _)| number);
        own.into_iter()
            .chain(fit)
            .map(move |number| (number, complete))
    };
    let both = |complete| having(picture, complete).chain(having(!picture, complete));
    both(true).chain(both(false)).collect()
}

/// Joins or changes the characters beside it and is never drawn itself.
fn says_nothing(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}')
}

/// As terminals have it: what Unicode calls an emoji has two cells, and a
/// sign like `✔` is text unless the text asks for the picture.
fn is_picture(text: &str, wide: bool) -> bool {
    // Wide for another reason, and text by themselves.
    let sign = text.starts_with(['\u{3030}', '\u{303d}', '\u{3297}', '\u{3299}']);
    (wide && !sign) || text.contains('\u{fe0f}')
}

/// The installed fonts as the system orders them for `font`, or `None` if it
/// does not say. Takes a tenth of a second: not for the window's thread.
pub fn installed(font: &str, system: &TextSystem) -> Option<Installed> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let format = "%{family}\t%{weight}\t%{slant}\t%{color}\t%{index}\t%{file}\t%{charset}\n";
    // A name with a `-` or `:` would be read as more than a name.
    let font: String = font
        .chars()
        .flat_map(|c| {
            matches!(c, '-' | ':' | ',' | '\\')
                .then_some('\\')
                .into_iter()
                .chain([c])
        })
        .collect();
    let listed_for = format!("{font},monospace");
    let asked = ["--all", "--format", format, "--", &listed_for];
    let mut command = Command::new("fc-match");
    let said = fontconfig::said_within(command.args(asked), fontconfig::PATIENCE)?;
    let names = system.all_font_names();
    let names: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
    let installed = listed(&String::from_utf8_lossy(&said), |name| names.contains(name));
    (!installed.0.is_empty()).then_some(installed)
}

/// What GPUI takes for a font it does not have (`TextSystem::new`). It panics
/// if none of these is there.
const INSTEAD: [&str; 8] = [
    "Helvetica",
    "Segoe UI",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];

/// Whether GPUI has a font called `name`. It lists one name of each font and
/// goes by the others too, so it is asked for one not listed: a font it does
/// not have becomes the same as any such.
pub fn knows(system: &TextSystem, name: &str) -> bool {
    let listed = system.all_font_names();
    let is_listed = |name: &str| listed.iter().any(|there| there == name);
    if name.is_empty() || is_listed(name) {
        return !name.is_empty();
    }
    let taken = |name: &str| system.resolve_font(&gpui_kit::font(name.to_owned()));
    INSTEAD.into_iter().any(is_listed) && taken(name) != taken("no font is called this")
}

/// Reads fontconfig's list. A font goes by the first of its names GPUI
/// `knows`.
fn listed(said: &str, knows: impl Fn(&str) -> bool) -> Installed {
    let mut families: Vec<Family> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    for line in said.lines() {
        let mut fields = line.split('\t');
        let mut next = || fields.next().unwrap_or_default();
        let (names, weight, slant, colour) = (next(), next(), next(), next());
        let (index, file, has) = (next(), next(), next());
        let Some(name) = names.split(',').find(|name| knows(name)) else {
            continue;
        };
        let number = |text: &str, or: i32| text.parse().unwrap_or(or);
        // 80 is regular. Any upright face is plainer than a slanted one.
        let off = (number(weight, 80) - 80).abs() + number(slant, 0) * 1000;
        let family = Family {
            name: name.to_owned().into(),
            file: file.into(),
            // The upper half names a variable font's instance.
            index: index.parse::<u32>().unwrap_or(0) & 0xffff,
            off,
            coloured: colour == "True",
            has: has.split(' ').filter_map(span).collect(),
        };
        if family.has.is_empty() {
            continue;
        }
        match places.get(name) {
            Some(at) if families[*at].off > off => families[*at] = family,
            Some(_) => {}
            None => {
                places.insert(name, families.len());
                families.push(family);
            }
        }
    }
    for family in &mut families {
        family.has.sort_unstable();
    }
    drop_idle(&mut families);
    Installed(families)
}

/// Leaves out the fonts GPUI does not take as they are and that have nothing
/// an earlier one lacks: the others are all loaded at once.
fn drop_idle(families: &mut Vec<Family>) {
    // A bit for each character, for signs and for pictures.
    let words = (char::MAX as usize + 1) / 64;
    let mut had = [vec![0u64; words], vec![0u64; words]];
    families.retain(|family| {
        let had = &mut had[usize::from(family.coloured)];
        let mut new = false;
        for c in family
            .has
            .iter()
            .flat_map(|(from, to)| *from..=(*to).min(char::MAX.into()))
        {
            if let Some(word) = had.get_mut(c as usize / 64) {
                let bit = 1 << (c % 64);
                new |= *word & bit == 0;
                *word |= bit;
            }
        }
        new || family.has('m')
    });
}

/// `41-5a` or `41`.
fn span(text: &str) -> Option<(u32, u32)> {
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    let number = |text| u32::from_str_radix(text, 16).ok();
    Some((number(from)?, number(to)?))
}

/// Makes the ordered fonts ready in GPUI, and says for each whether it takes
/// it. For a thread of its own.
pub fn make_ready(order: &Order, own: &Font, system: &TextSystem) -> Vec<(Place, bool)> {
    let families = &order.installed.0;
    let font = |(at, face): Place| in_face(own, &families[at].name, face);
    if let Some(again) = &order.again {
        // GPUI takes no font without an `m`, and most fonts for other scripts
        // and for signs have none. It forgets what it knows of all the
        // others, so they go in together.
        let without = families.iter().filter(|f| order.add && !f.has('m'));
        let with_m = without.filter_map(|f| with_an_m(&f.file, f.index));
        if system.add_fonts(with_m.map(Into::into).collect()).is_err() {
            return order.wanted.iter().map(|place| (*place, false)).collect();
        }
        system.prewarm_fonts(&[own.clone(), own.clone().bold()]);
        for place in again {
            system.prewarm_fonts(&[font(*place)]);
        }
    }
    let usable = |place: Place| {
        let family = &families[place.0];
        let font = font(place);
        system.prewarm_fonts(std::slice::from_ref(&font));
        let id = system.resolve_font(&font);
        // A name GPUI does not know gets another font.
        let got = system.get_font_for_id(id).map(|font| font.family);
        let sample = family.has.first().map(|(from, _)| *from);
        let sample = sample.and_then(char::from_u32);
        let has = sample.is_some_and(|c| system.advance(id, px(10.), c).is_ok());
        has && got.as_ref() == Some(&family.name)
    };
    let wanted = order.wanted.iter();
    wanted.map(|place| (*place, usable(*place))).collect()
}

/// The font in `file` with an `m` that looks like its blank.
fn with_an_m(file: &Path, index: u32) -> Option<Vec<u8>> {
    let font = std::fs::read(file).ok()?;
    let mut signs = signs(&font, index)?;
    let blank = *signs.get(&' ').or_else(|| signs.values().next())?;
    signs.entry('m').or_insert(blank);
    with_signs(font, index, &signs)
}

/// The glyph of each character in a font.
fn signs(font: &[u8], index: u32) -> Option<BTreeMap<char, u16>> {
    let map = FontRef::from_index(font, index).ok()?.charmap();
    if !map.has_map() || map.is_symbol() {
        return None;
    }
    let mut signs = BTreeMap::new();
    for (c, glyph) in map.mappings() {
        if let (Some(sign), Ok(glyph)) = (char::from_u32(c), u16::try_from(glyph.to_u32())) {
            signs.insert(sign, glyph);
        }
    }
    Some(signs)
}

/// `font` with `signs` in place of its own table of characters, `cmap`. The
/// new table goes to the end of the file, and the entry that says where it is
/// points there.
fn with_signs(mut font: Vec<u8>, index: u32, signs: &BTreeMap<char, u16>) -> Option<Vec<u8>> {
    let number = |font: &[u8], at: usize| -> Option<usize> {
        let bytes = font.get(at..at.checked_add(4)?)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(bytes)).ok()
    };
    let head = if font.starts_with(b"ttcf") {
        number(&font, 12 + 4 * usize::try_from(index).ok()?)?
    } else {
        0
    };
    let count = number(&font, head.checked_add(4)?)? >> 16;
    let entry = (0..count)
        .map(|i| head + 12 + 16 * i)
        .find(|at| font.get(*at..at + 4) == Some(b"cmap"))?;
    while !font.len().is_multiple_of(4) {
        font.push(0);
    }
    let table = table_of(signs)?;
    let place = u32::try_from(font.len()).ok()?;
    let length = u32::try_from(table.len()).ok()?;
    font.get_mut(entry + 8..entry + 12)?
        .copy_from_slice(&place.to_be_bytes());
    font.get_mut(entry + 12..entry + 16)?
        .copy_from_slice(&length.to_be_bytes());
    font.extend(table);
    Some(font)
}

/// A `cmap` with one list, format 12: runs of characters whose glyphs follow
/// one another.
fn table_of(signs: &BTreeMap<char, u16>) -> Option<Vec<u8>> {
    let mut groups: Vec<[u32; 3]> = Vec::new();
    for (sign, glyph) in signs {
        let (sign, glyph) = (u32::from(*sign), u32::from(*glyph));
        match groups.last_mut() {
            Some([from, to, first]) if *to + 1 == sign && *first + (sign - *from) == glyph => {
                *to = sign;
            }
            _ => groups.push([sign, sign, glyph]),
        }
    }
    let count = u32::try_from(groups.len()).ok()?;
    let mut table = Vec::new();
    // Version 0, one list: for Windows, all of Unicode, 12 bytes from here.
    for short in [0u16, 1, 3, 10] {
        table.extend(short.to_be_bytes());
    }
    table.extend(12u32.to_be_bytes());
    // Format 12, and a field that is not used.
    table.extend(12u32.rotate_left(16).to_be_bytes());
    for long in [16 + 12 * count, 0, count] {
        table.extend(long.to_be_bytes());
    }
    table.extend(groups.into_iter().flatten().flat_map(u32::to_be_bytes));
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::{
        AT_ONCE, Draws, Fonts, INSTEAD, Installed, MOST_READY, OWN, Pick, Place, Room, State,
        Written, candidates, is_picture, knows, listed, signs, with_an_m, with_signs,
    };
    use crate::runs::Face;
    use gpui_kit::{
        Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, Pixels,
        PlatformTextSystem, RenderGlyphParams, Size, TextRenderingMode, TextSystem, font, px,
    };
    use std::borrow::Cow;
    use std::collections::BTreeMap;
    use std::process::Command;
    use std::sync::Arc;

    /// As `fc-match` prints it, in the order it prints it.
    const LIST: &str = "\
Mono NF,Mono\t80\t0\tFalse\t0\t/f/mono.ttf\t20-7e a0-ff 2714
Emoji\t80\t0\tTrue\t0\t/f/emoji.ttf\t23 2714 2733 fe0f 1f41d
Signs,Signs Bold\t200\t0\tFalse\t0\t/f/signs-bold.ttf\t20 2733
Signs\t80\t100\tFalse\t0\t/f/signs-slanted.ttf\t20 2733
Signs\t80\t0\tFalse\t65538\t/f/signs.ttc\t20 2708 2733 23f8-23fa
More Signs\t80\t0\tFalse\t0\t/f/more.ttf\t20 2733
Letters\t80\t0\tFalse\t0\t/f/letters.ttf\t20-7e 2733
Unknown to GPUI\t80\t0\tFalse\t0\t/f/unknown.ttf\t20 4e00-9fff
Han\t80\t0\tFalse\t0\t/f/han.ttf\t20 2733 4e00-9fff 301
broken line
Empty\t80\t0\tFalse\t0\t/f/empty.ttf\t
";

    fn installed() -> Installed {
        listed(LIST, |name| name != "Unknown to GPUI" && name != "Mono NF")
    }

    /// The names of the fonts asked for `text`, those that lack a mark last.
    fn asked(text: &str, wide: bool) -> Vec<String> {
        let installed = installed();
        candidates(&installed, text, is_picture(text, wide))
            .into_iter()
            .filter(|(_, complete)| *complete)
            .map(|(number, _)| match number {
                OWN => "own".to_owned(),
                number => installed.0[number - 1].name.to_string(),
            })
            .collect()
    }

    #[test]
    fn a_list_of_fonts_is_read() {
        let installed = installed();
        let names: Vec<_> = installed.0.iter().map(|f| f.name.to_string()).collect();
        // `More Signs` has nothing of its own, and no `m`.
        assert_eq!(names, ["Mono", "Emoji", "Signs", "Letters", "Han"]);
        let signs = &installed.0[2];
        // The upright, regular face, without the number of an instance.
        assert_eq!(signs.file.to_str(), Some("/f/signs.ttc"));
        assert_eq!(signs.index, 2);
        for (c, has) in [('⏷', false), ('⏸', true), ('⏺', true), ('⏻', false)] {
            assert_eq!(signs.has(c), has, "{c}");
        }
        assert!(!signs.has('\0') && !signs.has('\u{10ffff}'));
    }

    /// `✳` in one cell is a sign in the colour of the text. It came as a
    /// coloured picture two cells wide.
    #[test]
    fn a_sign_is_text_and_an_emoji_is_a_picture() {
        let signs = ["Signs", "Letters", "Han"];
        assert_eq!(
            asked("✳", false),
            [&["own"], &signs[..], &["Emoji"]].concat()
        );
        assert_eq!(
            asked("✳\u{fe0f}", true),
            [&["Emoji", "own"], &signs[..]].concat()
        );
        assert_eq!(asked("🐝", true), ["Emoji", "own"]);
        assert_eq!(asked("漢", true), ["own", "Han"]);
        assert_eq!(asked("✈", false), ["own", "Signs"]);
        // Wide, but not a picture by itself.
        assert!(!is_picture("㊗", true) && is_picture("㊗\u{fe0f}", true));
    }

    #[test]
    fn a_font_with_the_marks_goes_first() {
        let installed = installed();
        let all = candidates(&installed, "✳\u{301}", false);
        let han = installed.0.iter().position(|f| f.name == "Han").unwrap() + 1;
        assert_eq!(all[..2], [(OWN, true), (han, true)]);
        assert!(all[2..].iter().all(|(_, complete)| !complete));
        assert!(all.len() > 4, "{all:?}");
    }

    /// Stands for GPUI. `Mono` is the own font. It has `✔`, twice as wide as
    /// a cell, and `Signs` has all its signs that wide.
    struct Drawn;

    impl Draws for Drawn {
        fn width(&self, font: &Font, _: Pixels, c: char) -> Option<Pixels> {
            let has = match font.family.as_ref() {
                "Mono" => c.is_ascii() || c == '✔',
                "Signs" => matches!(c, '✈' | '✳'),
                "Han" => matches!(c, '漢' | '\u{301}'),
                _ => false,
            };
            has.then_some(px(if c.is_ascii() { 10. } else { 20. }))
        }
    }

    /// GPUI while it loads fonts.
    struct Busy;

    impl Draws for Busy {
        fn width(&self, _: &Font, _: Pixels, c: char) -> Option<Pixels> {
            panic!("the window would stand still for {c}");
        }
    }

    #[test]
    fn a_character_waits_for_its_font_and_stays_in_its_cells() {
        let face = Face::default();
        let mut fonts = Fonts::new(font("Mono"));
        let pick = |fonts: &mut Fonts, text, room| fonts.pick(text, room, face, &Drawn);
        let plain = Pick::Written(Written::PLAIN);
        fonts.fit(px(16.), px(10.));
        assert_eq!(pick(&mut fonts, "a", Room::Cell), plain);
        // What the own font has is there from the start.
        assert_eq!(pick(&mut fonts, "✔", Room::Cell), plain);
        for (text, room) in [
            ("✈", Room::Cell),
            // A mark it lacks, and a picture.
            ("✔\u{301}", Room::Cell),
            ("✔\u{fe0f}", Room::Wide),
            ("✔", Room::Wide),
        ] {
            assert_eq!(pick(&mut fonts, text, room), Pick::Later, "{text}");
        }
        assert!(fonts.order().is_none(), "nothing is known to be installed");

        fonts.found(Some(installed()));
        // The own font's signs may reach out of their cell.
        assert_eq!(pick(&mut fonts, "✔", Room::Cell), plain);
        assert_eq!(pick(&mut fonts, "✈", Room::Cell), Pick::Later);
        // No font is made ready for what none has.
        assert_eq!(pick(&mut fonts, "⏻", Room::Cell), Pick::Missing);
        let order = fonts.order().unwrap();
        let name = |place: &Place| order.installed.0[place.0].name.to_string();
        assert_eq!(order.wanted.iter().map(name).collect::<Vec<_>>(), ["Signs"]);
        // It has no `m`, so all without one are added now, and never again.
        assert!(order.add && order.again.as_deref() == Some(&[]));

        // While GPUI loads it, it is asked nothing.
        assert!(fonts.order().is_none());
        let busy = |fonts: &mut Fonts, text, room| fonts.pick(text, room, face, &Busy);
        assert_eq!(busy(&mut fonts, "✔", Room::Cell), plain);
        assert_eq!(busy(&mut fonts, "ü", Room::Cell), plain);
        // Known from before.
        assert_eq!(busy(&mut fonts, "⏻", Room::Cell), Pick::Missing);
        assert_eq!(busy(&mut fonts, "✔\u{fe0f}", Room::Wide), Pick::Later);
        // The own font has it, but a picture comes first.
        assert_eq!(busy(&mut fonts, "✔", Room::Wide), Pick::Later);
        assert_eq!(busy(&mut fonts, "漢", Room::Wide), Pick::Later);

        let signs = order.wanted[0];
        fonts.ready(&[(signs, true)]);
        assert!(fonts.order().is_none());
        let with = |scale| {
            Pick::Written(Written {
                font: signs.0 + 1,
                scale,
                text: None,
            })
        };
        assert_eq!(pick(&mut fonts, "✈", Room::Cell), with(0.5));
        assert_eq!(pick(&mut fonts, "✈", Room::CellAndBlank), with(1.));
        // Its bold face is another one to make ready.
        let bold = Face { bold: true, ..face };
        let heavy = fonts.pick("✈", Room::Cell, bold, &Drawn);
        assert_eq!(heavy, Pick::Later);
        let order = fonts.order().unwrap();
        assert_eq!(order.wanted, [(signs.0, bold)]);
        fonts.ready(&[(order.wanted[0], true)]);
        // Listed, but not in the font as GPUI reads it: the next one.
        assert_eq!(pick(&mut fonts, "⏺", Room::Cell), Pick::Missing);

        // One GPUI does not take is not asked for again.
        assert_eq!(pick(&mut fonts, "漢", Room::Wide), Pick::Later);
        let order = fonts.order().unwrap();
        assert!(!order.add && order.again.is_none());
        let han = order.wanted[0];
        fonts.ready(&[(han, false)]);
        assert_eq!(pick(&mut fonts, "漢", Room::Wide), Pick::Missing);
        assert!(fonts.order().is_none());
        // A mark no font has is left out, and its character stays.
        let without = Pick::Written(Written {
            text: Some("✔".into()),
            ..Written::PLAIN
        });
        assert_eq!(pick(&mut fonts, "✔\u{302}", Room::Cell), without);

        // Where the system does not say, GPUI looks by itself.
        fonts.found(None);
        assert_eq!(pick(&mut fonts, "漢", Room::Wide), plain);
    }

    /// GPUI with every character in every font but the own one.
    struct NotOwn;

    impl Draws for NotOwn {
        fn width(&self, font: &Font, _: Pixels, _: char) -> Option<Pixels> {
            (font.family != "Mono").then_some(px(10.))
        }
    }

    /// Each sign in a font of its own, more of them than GPUI remembers.
    #[test]
    fn fonts_are_made_ready_a_few_at_a_time_and_not_too_many() {
        let signs: Vec<char> = ('\u{4e00}'..).take(MOST_READY + 20).collect();
        let line = |c: &char| {
            let code = u32::from(*c);
            format!("Font {code}\t80\t0\tFalse\t0\t/f/{code}\t6d {code:x}")
        };
        let list: Vec<String> = signs.iter().map(line).collect();
        let mut fonts = Fonts::new(font("Mono"));
        fonts.found(Some(listed(&list.join("\n"), |_| true)));
        let pick = |fonts: &mut Fonts, c: char| {
            fonts.pick(&c.to_string(), Room::Wide, Face::default(), &NotOwn)
        };
        let mut forgot = 0;
        for some in signs.chunks(AT_ONCE * 2) {
            for c in some {
                assert_eq!(pick(&mut fonts, *c), Pick::Later, "{c}");
            }
            while let Some(order) = fonts.order() {
                assert!(order.wanted.len() <= AT_ONCE && !order.add);
                forgot += usize::from(order.again.is_some());
                let made: Vec<_> = order.wanted.iter().map(|place| (*place, true)).collect();
                fonts.ready(&made);
                let ready = fonts.states.values().filter(|s| **s == State::Ready);
                assert!(ready.count() <= MOST_READY);
            }
        }
        assert_eq!(forgot, 1);
        let last = signs.last().unwrap();
        assert!(matches!(pick(&mut fonts, *last), Pick::Written(_)));
        // Forgotten, and asked for again.
        assert_eq!(pick(&mut fonts, signs[0]), Pick::Later);
        assert_eq!(fonts.order().unwrap().wanted.len(), 1);
    }

    /// GPUI takes no font without an `m`. One gets it, and keeps the glyphs
    /// of everything else.
    #[test]
    fn a_font_gets_an_m() {
        let said = Command::new("fc-match")
            .args(["--format", "%{file}", "DejaVu Sans"])
            .output();
        let Ok(file) = said.map(|said| String::from_utf8(said.stdout).unwrap()) else {
            return;
        };
        let font = std::fs::read(&file).unwrap();
        let mut without = signs(&font, 0).unwrap();
        assert!(
            without.remove(&'m').is_some() && without.len() > 100,
            "{file}"
        );
        let without_m = with_signs(font, 0, &without).unwrap();
        assert_eq!(signs(&without_m, 0).unwrap(), without);

        let root = crate::testdir("fonts");
        let file = root.join("without-m");
        std::fs::write(&file, without_m).unwrap();
        let mut got = signs(&with_an_m(&file, 0).unwrap(), 0).unwrap();
        assert_eq!(got.remove(&'m'), Some(without[&' ']));
        assert_eq!(got, without);
    }

    /// Files are read as they are: a broken one is no font, and no panic.
    #[test]
    fn a_broken_font_is_none() {
        let signs = BTreeMap::from([('a', 1)]);
        let collection = b"ttcf\0\x01\0\0\0\0\0\x01\xff\xff\xff\xff";
        for broken in [&b""[..], b"ttcf", b"\0\x01\0\0\xff\xff", collection] {
            assert_eq!(with_signs(broken.to_vec(), 0, &signs), None);
        }
        assert_eq!(
            super::with_an_m(std::path::Path::new("/nonexistent"), 0),
            None
        );
    }

    /// GPUI with these fonts and no other, each by its names. It lists the
    /// first of them and finds a font by all, as it does on Linux.
    struct Only(&'static [&'static [&'static str]]);

    impl PlatformTextSystem for Only {
        fn all_font_names(&self) -> Vec<String> {
            self.0.iter().map(|names| names[0].to_owned()).collect()
        }
        fn font_id(&self, font: &Font) -> gpui_kit::Result<FontId> {
            let called = |names: &&[&str]| names.contains(&font.family.as_ref());
            let at = self.0.iter().position(called);
            at.map(FontId).ok_or(std::fmt::Error.into())
        }
        fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> gpui_kit::Result<()> {
            unimplemented!()
        }
        fn font_metrics(&self, _: FontId) -> FontMetrics {
            unimplemented!()
        }
        fn typographic_bounds(&self, _: FontId, _: GlyphId) -> gpui_kit::Result<Bounds<f32>> {
            unimplemented!()
        }
        fn advance(&self, _: FontId, _: GlyphId) -> gpui_kit::Result<Size<f32>> {
            unimplemented!()
        }
        fn glyph_for_char(&self, _: FontId, _: char) -> Option<GlyphId> {
            unimplemented!()
        }
        fn glyph_raster_bounds(
            &self,
            _: &RenderGlyphParams,
        ) -> gpui_kit::Result<Bounds<DevicePixels>> {
            unimplemented!()
        }
        fn rasterize_glyph(
            &self,
            _: &RenderGlyphParams,
            _: Bounds<DevicePixels>,
        ) -> gpui_kit::Result<(Size<DevicePixels>, Vec<u8>)> {
            unimplemented!()
        }
        fn layout_line(&self, _: &str, _: Pixels, _: &[FontRun]) -> LineLayout {
            unimplemented!()
        }
        fn recommended_rendering_mode(&self, _: FontId, _: Pixels) -> TextRenderingMode {
            unimplemented!()
        }
    }

    const NERD: &[&str] = &["JetBrainsMono Nerd Font", "JetBrainsMono NF"];

    #[test]
    fn a_font_is_known_by_each_of_its_names() {
        let system = TextSystem::new(Arc::new(Only(&[NERD, &["Noto Sans"]])));
        // The last is what GPUI takes for a font it does not have.
        for name in ["JetBrainsMono Nerd Font", "JetBrainsMono NF", "Noto Sans"] {
            assert!(knows(&system, name), "{name}");
        }
        for name in ["JetBrainsMono Nerd Fond", "jetbrainsmono nf", ""] {
            assert!(!knows(&system, name), "{name:?}");
        }
    }

    /// GPUI panics if it is asked for a font it does not have, and has none
    /// to take instead.
    #[test]
    fn a_font_is_looked_for_where_nothing_can_stand_in() {
        let system = TextSystem::new(Arc::new(Only(&[NERD])));
        assert!(knows(&system, "JetBrainsMono Nerd Font"));
        assert!(!knows(&system, "JetBrainsMono Nerd Fond"));
    }

    /// The list is a copy, and GPUI says its own only when it panics.
    #[test]
    fn the_fonts_taken_instead_are_those_of_gpui() {
        let ask = || TextSystem::new(Arc::new(Only(&[]))).resolve_font(&gpui_kit::font("none"));
        let said = std::panic::catch_unwind(ask).unwrap_err();
        let said = said.downcast::<String>().unwrap();
        let (_, names) = said.split_once("fallbacks: ").unwrap();
        // Zed's own fonts, which are not installed by these names.
        let names = names.split(", ").filter(|name| !name.starts_with('.'));
        assert_eq!(names.collect::<Vec<_>>(), INSTEAD);
    }
}
