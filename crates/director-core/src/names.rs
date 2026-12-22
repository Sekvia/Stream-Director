//! Turns chat usernames into something a streamer would actually say out loud:
//! "Ivan_BG1987" -> "Ivan", "xX_Sl4yer_Xx" -> "Slayer", "@MariaPetrova-x4b2k" -> "Maria".
//!
//! Done in code rather than in the prompt, so it works every time: Claude only ever gets the short name.
//! `NameGuard` is the second check, for full names the host reads off the screen.

use crate::events::ChatMessage;
use icu_normalizer::ComposingNormalizer;
use std::collections::HashMap;

/// Whole names up to this many letters are said in full ("Dark Wolf"); longer ones are cut at a word.
const MAX_LETTERS: usize = 10;
/// A single word longer than this can't be cut sensibly in code ("crazybulgarianguy").
const LONG_WORD: usize = 12;

/// Names that say nothing about the person.
const GENERIC: [&str; 6] = ["user", "guest", "viewer", "anon", "unknown", "null"];
/// Platform tags and the like at the end of a name.
const END_TAGS: [&str; 13] = [
    "ttv", "tv", "yt", "ytb", "twitch", "youtube", "kick", "live", "official", "channel", "gaming",
    "xx", "xxx",
];
const START_TAGS: [&str; 9] = [
    "ttv", "yt", "xx", "xxx", "its", "im", "iam", "real", "official",
];
/// A shortened name shouldn't end on one of these ("Ivan From").
const LINK_WORDS: [&str; 17] = [
    "the", "of", "from", "and", "in", "is", "de", "for", "on", "at", "with", "my", "to", "a", "an",
    "van", "von",
];

/// The name as the host should say it, or None when nothing in it can be said naturally.
pub fn spoken_name(raw: &str) -> Option<String> {
    // Fancy lettering (𝓘𝓿𝓪𝓷, Ｉｖａｎ) becomes plain letters.
    let plain = ComposingNormalizer::new_nfkc().normalize(raw).into_owned();
    let mut name = plain
        .trim_matches(|c: char| !is_letter(c) && !c.is_ascii_digit())
        .to_string();
    drop_random_suffix(&mut name);
    let name = name.trim_matches(|c: char| !is_letter(c) || c.is_numeric());
    let lower = name.to_lowercase();
    // "xX_Name_Xx"
    let name = if lower.starts_with("xx") && lower.ends_with("xx") {
        name.trim_matches(['x', 'X'])
    } else {
        name
    };

    let mut words = split_words(&undo_digit_letters(name));
    words.retain(|w| w.chars().count() > 1 || !w.is_ascii());
    words.retain(|w| pronounceable(w));
    let is = |w: &str, list: &[&str]| list.contains(&w.to_lowercase().as_str());
    while words.len() > 1 && is(words.last().unwrap(), &END_TAGS) {
        words.pop();
    }
    while words.len() > 1
        && (is(&words[0], &START_TAGS) || (is(&words[0], &["the"]) && is(&words[1], &["real"])))
    {
        words.remove(0);
    }
    // A country or clan tag at the end: "Ivan_BG".
    while words.len() > 1 && is_short_caps(words.last().unwrap()) && !is_short_caps(&words[0]) {
        words.pop();
    }
    if words.is_empty() || (words.len() == 1 && is(&words[0], &GENERIC)) {
        return None;
    }

    let mut letters = 0;
    let mut take = 0;
    for w in &words {
        letters += w.chars().count();
        if letters > MAX_LETTERS {
            break;
        }
        take += 1;
    }
    if take < words.len() {
        while take > 0 && is(&words[take - 1], &LINK_WORDS) {
            take -= 1;
        }
    }
    let too_little = take == 0 || (take == 1 && words.len() > 1 && words[0].chars().count() < 3);
    let picked: Vec<String> = if too_little {
        // "TheDestroyerOfWorlds": skip the small words and use the first real one.
        let main = words
            .iter()
            .find(|w| w.chars().count() >= 3 && !is(w, &LINK_WORDS))
            .unwrap_or(&words[0]);
        vec![tidy(main)]
    } else {
        words[..take].iter().map(|w| tidy(w)).collect()
    };
    Some(picked.join(" "))
}

/// One long word without a place to cut it: Claude is asked to shorten it.
pub fn is_long(spoken: &str) -> bool {
    spoken
        .split(' ')
        .any(|w| w.is_ascii() && w.len() > LONG_WORD)
}

/// Replaces "@SomeName_99" inside a chat message with the spoken name.
pub fn shorten_mentions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let after = &after[1..];
        let len = after.find(|c| !is_name_char(c)).unwrap_or(after.len());
        let handle = after[..len].trim_end_matches(['.', '-']);
        // "mail@example.com" isn't a mention.
        let mention = !out.chars().last().is_some_and(char::is_alphanumeric);
        if mention && !handle.is_empty() {
            out.push_str(&spoken_name(handle).unwrap_or_else(|| "someone".into()));
            rest = &after[handle.len()..];
        } else {
            out.push('@');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Checks the host's words as they stream in and swaps a chatter's full username for the spoken one.
/// Holds back the last, possibly unfinished word, so "Ivan_" + "BG99" is still caught.
#[derive(Default)]
pub struct NameGuard {
    names: HashMap<String, String>,
    held: String,
}

impl NameGuard {
    pub fn new<'a>(chat: impl IntoIterator<Item = &'a ChatMessage>) -> Self {
        let mut names = HashMap::new();
        for m in chat {
            let raw = m.author.trim().trim_start_matches('@');
            // Plain names could be ordinary words ("Pizza"); only names with digits or symbols need this.
            if raw.chars().all(char::is_alphabetic) || !raw.chars().all(is_name_char) {
                continue;
            }
            // Numbers only: "2024" may well be a year.
            if !raw.chars().any(char::is_alphabetic) {
                continue;
            }
            let spoken = spoken_name(raw).unwrap_or_else(|| "friend".into());
            names.insert(raw.to_lowercase(), spoken);
        }
        Self {
            names,
            held: String::new(),
        }
    }

    pub fn push(&mut self, piece: &str) -> String {
        self.held.push_str(piece);
        let done = self
            .held
            .rfind(|c| !is_name_char(c) && c != '@')
            .map_or(0, |i| {
                i + self.held[i..].chars().next().map_or(0, char::len_utf8)
            });
        let rest = self.held.split_off(done);
        let ready = std::mem::replace(&mut self.held, rest);
        self.replace(&ready)
    }

    /// The held-back last word. Call when the line is complete.
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.held);
        self.replace(&rest)
    }

    fn replace(&self, text: &str) -> String {
        if self.names.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let len = rest.find(|c| !is_name_char(c)).unwrap_or(rest.len());
            if len == 0 {
                out.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let run = &rest[..len];
            // A full stop after the name isn't part of it.
            let known = [run, run.trim_end_matches(['.', '-', '_'])]
                .into_iter()
                .find_map(|n| self.names.get(&n.to_lowercase()).map(|s| (n.len(), s)));
            match known {
                Some((n, spoken)) => {
                    if out.ends_with('@') {
                        out.pop();
                    }
                    out.push_str(spoken);
                    out.push_str(&run[n..]);
                }
                None => out.push_str(run),
            }
            rest = &rest[len..];
        }
        out
    }
}

fn is_name_char(c: char) -> bool {
    is_letter(c) || c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn is_letter(c: char) -> bool {
    // Indic and Thai vowel/tone marks belong to the word even though they aren't "alphabetic".
    c.is_alphabetic() || (('\u{0900}'..='\u{0EFF}').contains(&c) && !c.is_numeric())
}

fn is_short_caps(w: &str) -> bool {
    w.chars().count() <= 3 && w.chars().all(char::is_uppercase)
}

/// YouTube adds "-x4b2k" to handles it makes up itself ("@MariaPetrova-x4b2k", "@user-ab1cd2ef3g").
fn drop_random_suffix(name: &mut String) {
    let Some(i) = name.rfind('-') else { return };
    let tail = &name[i + 1..];
    if i > 0
        && (2..=12).contains(&tail.len())
        && tail
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && tail.chars().any(|c| c.is_ascii_digit())
    {
        name.truncate(i);
    }
}

/// Digits used as letters inside a word: "Sl4yer" -> "Slayer", "l33t" -> "leet".
/// Digits between two whole words stay separators ("gamer4life", "Mike2Cool").
fn undo_digit_letters(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let end = (i..c.len())
            .find(|&j| !c[j].is_ascii_digit())
            .unwrap_or(c.len());
        // Letters directly before and after the digits, up to the next word ("D3athSt|4|lker").
        let word_start = |j: usize| j > 0 && c[j].is_uppercase() && c[j - 1].is_lowercase();
        let mut left = 0;
        while left < i && is_letter(c[i - 1 - left]) {
            left += 1;
            if word_start(i - left) {
                break;
            }
        }
        let mut right = 0;
        while end + right < c.len()
            && is_letter(c[end + right])
            && (right == 0 || !word_start(end + right))
        {
            right += 1;
        }
        let same = c[i..end].iter().all(|d| *d == c[i]);
        let letter = match c[i] {
            '0' => Some('o'),
            // "A1ex" but "M1ke"
            '1' if i > 0 && "aeiouAEIOU".contains(c[i - 1]) => Some('l'),
            '1' => Some('i'),
            '3' => Some('e'),
            '4' => Some('a'),
            '5' => Some('s'),
            '7' => Some('t'),
            _ => None,
        };
        let inside_word = left > 0
            && right > 0
            && !(c[i] == '4' && left >= 3 && right >= 3)
            && !(c[i - 1].is_lowercase() && c[end].is_uppercase());
        match letter {
            Some(l) if inside_word && same && end - i <= 2 => {
                let upper = c[i - 1].is_uppercase() && c[end].is_uppercase();
                for _ in i..end {
                    out.push(if upper { l.to_ascii_uppercase() } else { l });
                }
            }
            _ => out.push(' '),
        }
        i = end;
    }
    out
}

/// Splits at symbols, digits and capitals ("DarkWolf", "dark_wolf", "TVIvan").
fn split_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    for chunk in name.split(|c: char| !is_letter(c) && c != '\'' && c != '’') {
        let c: Vec<char> = chunk.chars().filter(|c| is_letter(*c)).collect();
        if c.is_empty() {
            continue;
        }
        let mut parts: Vec<String> = vec![String::new()];
        for i in 0..c.len() {
            let after_small = i > 0 && c[i - 1].is_lowercase() && c[i].is_uppercase();
            let after_caps = i > 1
                && c[i - 2].is_uppercase()
                && c[i - 1].is_uppercase()
                && c[i].is_uppercase()
                && c.get(i + 1).is_some_and(|n| n.is_lowercase());
            if after_small || after_caps {
                parts.push(String::new());
            }
            parts.last_mut().unwrap().push(c[i]);
        }
        // Random capitals ("iVaN") aren't word breaks.
        if parts.len() > 1 && c.len() < parts.len() * 5 / 2 {
            words.push(c.iter().collect());
        } else {
            words.append(&mut parts);
        }
    }
    words
}

/// False for letter soup like "xkcdqw". Only judged for plain Latin letters.
fn pronounceable(w: &str) -> bool {
    if !w.is_ascii() || w.len() < 4 {
        return true;
    }
    let vowel = |c: char| "aeiouy".contains(c.to_ascii_lowercase());
    let mut run = 0;
    let mut longest = 0;
    for c in w.chars() {
        run = if vowel(c) { 0 } else { run + 1 };
        longest = longest.max(run);
    }
    w.chars().any(vowel) && longest < 6
}

/// "IVAN" / "ivan" / "iVaN" -> "Ivan"; "Ivaaaaan" -> "Ivaan"; "DJ" stays.
fn tidy(w: &str) -> String {
    let mut c: Vec<char> = Vec::new();
    for ch in w.chars() {
        let n = c.len();
        let same = |x: char| x.to_lowercase().eq(ch.to_lowercase());
        if n >= 2 && same(c[n - 1]) && same(c[n - 2]) {
            continue;
        }
        c.push(ch);
    }
    let caps = c.iter().all(|x| x.is_uppercase());
    let initials =
        caps && (c.len() < 3 || (c.len() == 3 && !c.iter().any(|x| "AEIOUY".contains(*x))));
    if initials {
        return c.into_iter().collect();
    }
    let first = c[0].to_uppercase();
    first
        .chain(c[1..].iter().flat_map(|x| x.to_lowercase()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Platform;

    fn check(cases: &[(&str, &str)]) {
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(raw, want)| {
                let got = spoken_name(raw).unwrap_or_default();
                (got != *want).then(|| format!("{raw}: got {got:?}, want {want:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn numbers_and_symbols_are_never_said() {
        check(&[
            ("Ivan", "Ivan"),
            ("ivan1987", "Ivan"),
            ("Ivan_BG", "Ivan"),
            ("Ivan_BG1987", "Ivan"),
            ("99ivan99", "Ivan"),
            ("@maria.k-22", "Maria"),
            ("Mike2Cool", "Mike Cool"),
            ("gamer4life", "Gamer Life"),
            ("MikeTV", "Mike"),
            ("ttv_mike", "Mike"),
            ("VISIBLEKAIRO", "Visiblekairo"),
            ("DJ_Mike77", "DJ Mike"),
            ("★Ivan★", "Ivan"),
            ("O'Brien", "Obrien"),
        ]);
        for raw in [
            "a1b2c3",
            "x9_mike_9x",
            "J0hn-D03",
            "pro100player",
            "Zoë_1",
            "Иван_1987",
        ] {
            let n = spoken_name(raw).unwrap_or_default();
            assert!(!n.chars().any(|c| c.is_numeric() || c == '_'), "{raw}: {n}");
        }
    }

    #[test]
    fn long_names_are_cut_at_a_word() {
        check(&[
            ("DarkWolf", "Dark Wolf"),
            ("BigBadWolf", "Big Bad Wolf"),
            ("AlexanderTheGreatest", "Alexander"),
            ("IvanFromSofia", "Ivan"),
            ("TheDestroyerOfWorlds", "Destroyer"),
            ("TheRealMike", "Mike"),
            ("maria_petrova_official", "Maria"),
            ("John Smith Photography", "John Smith"),
        ]);
        // No place to cut: passed on whole, and flagged so Claude shortens it.
        assert!(is_long(&spoken_name("crazybulgarianguy88").unwrap()));
        assert!(!is_long("Alexander") && !is_long("Dark Wolf"));
    }

    #[test]
    fn strange_names() {
        check(&[
            ("xX_Sl4yer_Xx", "Slayer"),
            ("xXSlayerXx99", "Slayer"),
            ("cr4zyb0y", "Crazyboy"),
            ("st3v3n", "Steven"),
            ("D3athSt4lker", "Death"),
            ("Max1mus", "Maximus"),
            ("A1ex", "Alex"),
            ("M1ke", "Mike"),
            ("iVaN", "Ivan"),
            ("Ivaaaaaan", "Ivaan"),
            ("𝓘𝓿𝓪𝓷", "Ivan"),
            ("Иван1987", "Иван"),
            ("@MariaPetrova-x4b2k", "Maria"),
            // Nothing sayable: the host answers without a name.
            ("@user-ab1cd2ef3g", ""),
            ("user8472910", ""),
            ("xkcdqwrt", ""),
            ("12345", ""),
            ("___", ""),
            ("", ""),
        ]);
    }

    #[test]
    fn mentions_inside_messages_are_shortened() {
        assert_eq!(
            shorten_mentions("@Ivan_BG99 you're wrong, ask @user-ab1cd2ef3g."),
            "Ivan you're wrong, ask someone."
        );
        assert_eq!(
            shorten_mentions("mail me@test1.com @ 5"),
            "mail me@test1.com @ 5"
        );
    }

    fn from(author: &str) -> ChatMessage {
        ChatMessage {
            id: 1,
            platform: Platform::Kick,
            author: author.into(),
            text: "hello".into(),
            at: 0.0,
        }
    }

    #[test]
    fn guard_catches_full_names_in_what_the_host_says() {
        let chat = [
            from("Ivan_BG99"),
            from("@pete-22"),
            from("Pizza"),
            from("2024"),
            from("user123"),
        ];
        let mut g = NameGuard::new(&chat);
        // Split in the middle of the name, as it streams in.
        let mut said = String::new();
        for p in [
            "Good one, Iv",
            "an_B",
            "G99",
            "! Pizza in 2024? @pete",
            "-22's idea. Hi user123",
            ".",
        ] {
            said.push_str(&g.push(p));
        }
        said.push_str(&g.finish());
        assert_eq!(
            said,
            "Good one, Ivan! Pizza in 2024? Pete's idea. Hi friend."
        );

        // Everything else comes through untouched.
        let text = "[happy] The RTX 5060 costs 3.500 kr, 50% off. Wow…";
        let mut said = String::new();
        for c in text.chars() {
            said.push_str(&g.push(&c.to_string()));
        }
        said.push_str(&g.finish());
        assert_eq!(said, text);
    }
}
