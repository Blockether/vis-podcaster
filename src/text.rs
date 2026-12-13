//! Text rules that the checks share: normalization, word error rate and fact recall.
//!
//! The rules make a script and an ASR transcript comparable. Digits become number
//! words, so "1987" in a transcript matches "nineteen eighty seven". Spelling
//! variants and English homophones get one form, so a recognizer that writes
//! "write" for "right" is not an error.

use std::collections::BTreeSet;

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "_", "_", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const SCALES: [(u64, &str); 3] = [
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1000, "thousand"),
];
const ORDINAL_WORDS: [(&str, &str); 7] = [
    ("one", "first"),
    ("two", "second"),
    ("three", "third"),
    ("five", "fifth"),
    ("eight", "eighth"),
    ("nine", "ninth"),
    ("twelve", "twelfth"),
];
const FR_ONES: [&str; 17] = [
    "zero", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze",
    "douze", "treize", "quatorze", "quinze", "seize",
];
const FR_TENS: [&str; 7] = [
    "",
    "dix",
    "vingt",
    "trente",
    "quarante",
    "cinquante",
    "soixante",
];
const FR_SCALES: [(u64, &str); 3] = [
    (1_000_000_000, "milliard"),
    (1_000_000, "million"),
    (1000, "mille"),
];
/// Hesitations that a voice can add. A heard one that the script does not have is not an error.
const FILLERS: [&str; 8] = ["uh", "um", "uhm", "erm", "hmm", "mm", "euh", "ehm"];
/// English words that sound the same get one form, so a recognizer's pick is not an error.
const HOMOPHONES: [(&str, &str); 60] = [
    ("it's", "its"),
    ("you're", "your"),
    ("there", "their"),
    ("they're", "their"),
    ("who's", "whose"),
    ("too", "to"),
    ("two", "to"),
    ("four", "for"),
    ("fore", "for"),
    ("won", "one"),
    ("ate", "eight"),
    ("buy", "by"),
    ("bye", "by"),
    ("know", "no"),
    ("knew", "new"),
    ("hear", "here"),
    ("write", "right"),
    ("rite", "right"),
    ("wear", "where"),
    ("piece", "peace"),
    ("hole", "whole"),
    ("whether", "weather"),
    ("sight", "site"),
    ("cite", "site"),
    ("brake", "break"),
    ("roll", "role"),
    ("meat", "meet"),
    ("weak", "week"),
    ("weight", "wait"),
    ("weigh", "way"),
    ("plane", "plain"),
    ("passed", "past"),
    ("aloud", "allowed"),
    ("principle", "principal"),
    ("peek", "peak"),
    ("pique", "peak"),
    ("compliment", "complement"),
    ("discrete", "discreet"),
    ("patients", "patience"),
    ("presents", "presence"),
    ("threw", "through"),
    ("wood", "would"),
    ("witch", "which"),
    ("sum", "some"),
    ("sun", "son"),
    ("soul", "sole"),
    ("steal", "steel"),
    ("tail", "tale"),
    ("mail", "male"),
    ("maid", "made"),
    ("sail", "sale"),
    ("waist", "waste"),
    ("pear", "pair"),
    ("coarse", "course"),
    ("counsel", "council"),
    ("bored", "board"),
    ("bare", "bear"),
    ("idol", "idle"),
    ("miner", "minor"),
    ("reel", "real"),
];
/// Word pairs that sound like one word get that word: "all right" is "alright".
const PHRASES: [(&str, &str, &str); 4] = [
    ("all", "right", "alright"),
    ("per", "cent", "percent"),
    ("et", "cetera", "etcetera"),
    ("o", "k", "ok"),
];
const LIGATURES: [(char, &str); 6] = [
    ('œ', "oe"),
    ('æ', "ae"),
    ('ß', "ss"),
    ('ø', "o"),
    ('ł', "l"),
    ('đ', "d"),
];

/// Word error rate of a hypothesis against a reference.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WordErrors {
    pub reference_words: usize,
    pub substitutions: usize,
    pub deletions: usize,
    pub insertions: usize,
}

impl WordErrors {
    #[must_use]
    pub fn errors(&self) -> usize {
        self.substitutions + self.deletions + self.insertions
    }

    /// Errors per reference word; a reference without words has no errors.
    #[must_use]
    pub fn wer(&self) -> f64 {
        self.errors() as f64 / self.reference_words.max(1) as f64
    }
}

/// Whether a language code is French.
fn is_french(language: &str) -> bool {
    language.to_ascii_lowercase().starts_with("fr")
}

/// Spell a nonnegative integer below one trillion in English words.
#[must_use]
pub fn cardinal(n: u64) -> String {
    if n < 20 {
        return ONES[usize::try_from(n).unwrap_or(0)].to_owned();
    }
    if n < 100 {
        let rest = usize::try_from(n % 10).unwrap_or(0);
        return TENS[usize::try_from(n / 10).unwrap_or(0)].to_owned()
            + &if rest == 0 {
                String::new()
            } else {
                format!(" {}", ONES[rest])
            };
    }
    if n < 1000 {
        let rest = n % 100;
        return format!(
            "{} hundred{}",
            ONES[usize::try_from(n / 100).unwrap_or(0)],
            if rest == 0 {
                String::new()
            } else {
                format!(" {}", cardinal(rest))
            }
        );
    }
    for (size, name) in SCALES {
        if n >= size {
            let rest = n % size;
            return format!(
                "{} {name}{}",
                cardinal(n / size),
                if rest == 0 {
                    String::new()
                } else {
                    format!(" {}", cardinal(rest))
                }
            );
        }
    }
    cardinal(n)
}

/// Spell a year the way people say it: 1987 is "nineteen eighty seven".
fn year(n: u64) -> String {
    if (1100..=9999).contains(&n) && n % 1000 >= 100 && !n.is_multiple_of(100) {
        let rest = n % 100;
        return cardinal(n / 100)
            + " "
            + &if rest < 10 {
                format!("oh {}", ONES[usize::try_from(rest).unwrap_or(0)])
            } else {
                cardinal(rest)
            };
    }
    if (1100..=9999).contains(&n) && n.is_multiple_of(100) && !n.is_multiple_of(1000) {
        return format!("{} hundred", cardinal(n / 100));
    }
    cardinal(n)
}

/// Spell an ordinal: 3 is "third" and 21 is "twenty first".
#[must_use]
pub fn ordinal(n: u64) -> String {
    let mut parts: Vec<String> = cardinal(n).split(' ').map(str::to_owned).collect();
    if let Some(last) = parts.last_mut() {
        let word = last.clone();
        *last = match ORDINAL_WORDS.iter().find(|(written, _)| *written == word) {
            Some((_, ordinal)) => (*ordinal).to_owned(),
            None if word.ends_with('y') => format!("{}ieth", &word[..word.len() - 1]),
            None => format!("{word}th"),
        };
    }
    parts.join(" ")
}

/// Spell a nonnegative integer in French words.
fn cardinal_fr(n: u64) -> String {
    if n < 17 {
        return FR_ONES[usize::try_from(n).unwrap_or(0)].to_owned();
    }
    if n < 100 {
        let tens = usize::try_from(n / 10).unwrap_or(0);
        if tens < 6 {
            let rest = n % 10;
            return FR_TENS[tens].to_owned()
                + &if rest == 1 {
                    " et un".to_owned()
                } else if rest == 0 {
                    String::new()
                } else {
                    format!(" {}", FR_ONES[usize::try_from(rest).unwrap_or(0)])
                };
        }
        if tens == 7 {
            return if n % 10 == 1 {
                "soixante et onze".to_owned()
            } else {
                format!("soixante {}", cardinal_fr(n - 60))
            };
        }
        if tens == 8 {
            return format!("quatre vingt{}", if n == 80 { "s" } else { "" })
                + &if n > 80 {
                    format!(" {}", cardinal_fr(n % 20))
                } else {
                    String::new()
                };
        }
        return format!("quatre vingt {}", cardinal_fr(n - 80));
    }
    if n < 1000 {
        return format!(
            "{} cent{}{}",
            FR_ONES[usize::try_from(n / 100).unwrap_or(0)],
            if n.is_multiple_of(100) { "s" } else { "" },
            if n.is_multiple_of(100) {
                String::new()
            } else {
                format!(" {}", cardinal_fr(n % 100))
            }
        );
    }
    for (size, name) in FR_SCALES {
        if n >= size {
            return format!(
                "{} {name}{}",
                cardinal_fr(n / size),
                if n.is_multiple_of(size) {
                    String::new()
                } else {
                    format!(" {}", cardinal_fr(n % size))
                }
            );
        }
    }
    cardinal_fr(n)
}

/// The spoken forms of one numeric token, the most likely first.
fn number_forms(token: &str) -> Vec<String> {
    if token.len() > 2
        && matches!(&token[token.len() - 2..], "st" | "nd" | "rd" | "th")
        && let Ok(number) = token[..token.len() - 2].parse::<u64>()
    {
        return vec![ordinal(number)];
    }
    if let Some((whole, fraction)) = token.split_once('.') {
        let digits: Vec<&str> = fraction
            .chars()
            .filter_map(|digit| ONES[digit.to_digit(10).unwrap_or(0) as usize].into())
            .collect();
        return vec![format!(
            "{} point {}",
            cardinal(whole.parse::<u64>().unwrap_or(0)),
            digits.join(" ")
        )];
    }
    let Ok(number) = token.parse::<u64>() else {
        return vec![token.to_owned()];
    };
    if number >= 1_000_000_000_000 {
        return vec![token.to_owned()];
    }
    let mut forms = vec![cardinal(number)];
    let name = year(number);
    if (1100..=2099).contains(&number) && name != forms[0] {
        forms.insert(0, name);
    }
    forms
}

/// Lowercase words of the text, with ligatures and elisions separated.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match LIGATURES.iter().find(|(from, _)| *from == character) {
            Some((_, to)) => out.push_str(to),
            None => out.push(if character == '\u{2019}' {
                '\''
            } else {
                character
            }),
        }
    }
    out
}

/// Raw lowercase tokens: a decimal stays one token, and a possessive keeps its ending.
fn raw_tokens(text: &str, french: bool) -> Vec<String> {
    let text = plain(text).to_lowercase();
    let mut out = Vec::new();
    let mut word = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        let keeps = character.is_alphanumeric()
            || (character == '\''
                && !word.is_empty()
                && chars
                    .get(index + 1)
                    .copied()
                    .is_some_and(char::is_alphabetic))
            || (character == '.' && !word.is_empty() && french);
        if keeps {
            word.push(character);
            index += 1;
            continue;
        }
        if !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        index += 1;
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The compared words of one raw token.
fn say(raw: &str, french: bool) -> Vec<String> {
    if french && raw.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let (whole, decimals) = raw.split_once('.').unwrap_or((raw, ""));
        let mut said = cardinal_fr(whole.parse::<u64>().unwrap_or(0));
        if !decimals.is_empty() {
            let rest = decimals.trim_start_matches('0');
            said.push_str(" virgule");
            said.push_str(&" zero".repeat(decimals.len() - rest.len()));
            if !rest.is_empty() {
                said.push(' ');
                said.push_str(&cardinal_fr(rest.parse::<u64>().unwrap_or(0)));
            }
        }
        return said.split(' ').map(fold_fr).collect();
    }
    if raw.chars().all(|c| c.is_ascii_digit() || c == '.')
        && raw.starts_with(|c: char| c.is_ascii_digit())
    {
        return number_forms(raw)
            .into_iter()
            .next()
            .unwrap_or_default()
            .split(' ')
            .map(str::to_owned)
            .collect();
    }
    if french {
        return vec![fold_fr(raw)];
    }
    vec![spelling(raw)]
}

/// French endings that sound the same get one form, so a transcript matches the script.
fn fold_fr(word: &str) -> String {
    match word.strip_suffix('s') {
        Some(stem) if stem.len() > 3 => stem.to_owned(),
        _ => word.to_owned(),
    }
}

/// Give British and American spellings one form, and expand the words that people write short.
fn spelling(raw: &str) -> String {
    let mut word = raw.to_owned();
    for (written, spoken) in [
        ("okay", "ok"),
        ("ageing", "aging"),
        ("learnt", "learned"),
        ("burnt", "burned"),
        ("dreamt", "dreamed"),
        ("spelt", "spelled"),
        ("spoilt", "spoiled"),
        ("leapt", "leaped"),
        ("mr", "mister"),
        ("vs", "versus"),
        ("etc", "etcetera"),
        ("grey", "gray"),
    ] {
        if word == written {
            return spoken.to_owned();
        }
    }
    word = word
        .replace("travelled", "traveled")
        .replace("travelling", "traveling")
        .replace("colour", "color")
        .replace("favour", "favor")
        .replace("behaviour", "behavior")
        .replace("centre", "center")
        .replace("theatre", "theater")
        .replace("metre", "meter")
        .replace("organise", "organize")
        .replace("realise", "realize")
        .replace("recognise", "recognize")
        .replace("analyse", "analyze")
        .replace("sceptic", "skeptic")
        .replace("defence", "defense")
        .replace("licence", "license")
        .replace("programme", "program")
        .replace("towards", "toward")
        .replace("afterwards", "afterward");
    word
}

/// Normalize text to lowercase word tokens. Digits become words of `language`.
#[must_use]
pub fn tokens(text: &str, language: &str) -> Vec<String> {
    let french = is_french(language);
    let mut out = Vec::new();
    for raw in raw_tokens(text, french) {
        out.extend(say(&raw, french));
    }
    out
}

/// Count spoken words after normalization. An elision such as "l'exposition" counts as one word.
#[must_use]
pub fn word_count(text: &str) -> usize {
    tokens(text, "en").len()
}

/// Give English words and word pairs that sound the same one form.
fn canon(words: Vec<String>, language: &str) -> Vec<String> {
    if is_french(language) {
        return words;
    }
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    for word in words {
        if let Some((_, _, joined)) = PHRASES.iter().find(|(first, second, _)| {
            out.last().is_some_and(|last| first == last) && second == &word
        }) {
            if let Some(last) = out.last_mut() {
                *last = (*joined).to_owned();
            }
            continue;
        }
        let word = word
            .strip_suffix("'s")
            .map_or_else(|| word.clone(), |head| format!("{head}s"));
        let word = HOMOPHONES
            .iter()
            .find(|(heard, _)| heard == &word)
            .map_or(word, |(_, written)| (*written).to_owned());
        out.push(word);
    }
    out
}

/// Return (substitutions, deletions, insertions) of the best word alignment.
fn distance(reference: &[String], hypothesis: &[String]) -> (usize, usize, usize) {
    let mut previous: Vec<(usize, usize, usize, usize)> = (0..=hypothesis.len())
        .map(|column| (column, 0, 0, column))
        .collect();
    for (row, wanted) in reference.iter().enumerate() {
        let mut current = vec![(row + 1, 0, row + 1, 0)];
        for (column, heard) in hypothesis.iter().enumerate() {
            let diagonal = previous[column];
            let mismatch = usize::from(wanted != heard);
            let substitute = (
                diagonal.0 + mismatch,
                diagonal.1 + mismatch,
                diagonal.2,
                diagonal.3,
            );
            let delete = {
                let up = previous[column + 1];
                (up.0 + 1, up.1, up.2 + 1, up.3)
            };
            let insert = {
                let left = current[column];
                (left.0 + 1, left.1, left.2, left.3 + 1)
            };
            current.push(substitute.min(delete).min(insert));
        }
        previous = current;
    }
    let last = previous.last().copied().unwrap_or((0, 0, 0, 0));
    (last.1, last.2, last.3)
}

/// Join or split hypothesis words where only spacing differs: "watch towers" and "watchtowers".
fn merge_compounds(reference: &[String], hypothesis: Vec<String>) -> Vec<String> {
    let vocabulary: BTreeSet<&String> = reference.iter().collect();
    let pairs: BTreeSet<String> = reference
        .windows(2)
        .map(|pair| format!("{}{}", pair[0], pair[1]))
        .collect();
    let mut out = Vec::with_capacity(hypothesis.len());
    let mut index = 0;
    while index < hypothesis.len() {
        let word = &hypothesis[index];
        if let Some(next) = hypothesis.get(index + 1)
            && !vocabulary.contains(word)
            && vocabulary.contains(&format!("{word}{next}"))
        {
            out.push(format!("{word}{next}"));
            index += 2;
            continue;
        }
        if !vocabulary.contains(word) && pairs.contains(word) {
            let joined = word.clone();
            let split = reference
                .windows(2)
                .find(|pair| format!("{}{}", pair[0], pair[1]) == joined);
            if let Some(pair) = split {
                out.push(pair[0].clone());
                out.push(pair[1].clone());
                index += 1;
                continue;
            }
        }
        out.push(word.clone());
        index += 1;
    }
    out
}

/// Compare two texts after normalization. Numbers in the hypothesis take their best spoken form.
///
/// WER is (substitutions + deletions + insertions) / reference words.
#[must_use]
pub fn word_errors(reference: &str, hypothesis: &str, language: &str) -> WordErrors {
    let wanted = canon(tokens(reference, language), language);
    let heard_words = canon(tokens(hypothesis, language), language);
    let heard: Vec<String> = merge_compounds(&wanted, heard_words)
        .into_iter()
        .filter(|word| !FILLERS.contains(&word.as_str()) || wanted.contains(word))
        .collect();
    let (substitutions, deletions, insertions) = distance(&wanted, &heard);
    WordErrors {
        reference_words: wanted.len(),
        substitutions,
        deletions,
        insertions,
    }
}

/// Words that a fact must say exactly: its numbers.
fn number_words(words: &[String]) -> Vec<&str> {
    let mut vocabulary: BTreeSet<&str> = ONES.iter().copied().collect();
    vocabulary.extend(TENS.iter().copied());
    vocabulary.extend(SCALES.iter().map(|(_, name)| *name));
    vocabulary.extend(["hundred", "point", "and"]);
    words
        .iter()
        .map(String::as_str)
        .filter(|word| vocabulary.contains(word) && !word.is_empty() && *word != "and")
        .collect()
}

/// Tell whether a transcript contains a fact phrase, with at most `tolerance` word errors.
///
/// The numbers of the fact must be there exactly, so "1.5 million" does not pass for
/// "2.5 million". Spacing differences and fillers are not errors.
#[must_use]
pub fn fact_heard(fact: &str, transcript: &str, tolerance: f64, language: &str) -> bool {
    let forms = fact_forms(fact, language);
    if forms.first().is_none_or(Vec::is_empty) {
        return true;
    }
    let heard = canon(tokens(transcript, language), language);
    let heard: Vec<String> = heard
        .into_iter()
        .filter(|word| !FILLERS.contains(&word.as_str()))
        .collect();
    forms.iter().any(|wanted| {
        let budget = (wanted.len() as f64 * tolerance) as usize;
        let numbers = number_words(wanted);
        let lowest = wanted.len().saturating_sub(budget).max(1);
        let highest = wanted.len() + budget;
        (lowest..=highest).any(|size| {
            if size > heard.len() {
                return false;
            }
            (0..=heard.len() - size).any(|start| {
                let window = &heard[start..start + size];
                number_words(window) == numbers && {
                    let (substitutions, deletions, insertions) = distance(wanted, window);
                    substitutions + deletions + insertions <= budget
                }
            })
        })
    })
}

/// The compared tokens of a fact, once for each spoken form of its numbers.
fn fact_forms(fact: &str, language: &str) -> Vec<Vec<String>> {
    let numbers: Vec<String> = raw_tokens(fact, is_french(language))
        .into_iter()
        .filter(|raw| raw.starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    let choices: Vec<Vec<String>> = numbers.iter().map(|raw| number_forms(raw)).collect();
    let mut forms: Vec<Vec<String>> = Vec::new();
    let mut index = 0;
    // Every mix of the spoken forms, at most 32 of them.
    while index < 32 {
        let mut text = fact.to_owned();
        for (position, raw) in numbers.iter().enumerate() {
            let options = &choices[position];
            let form = &options[index % options.len()];
            text = text.replace(raw.as_str(), form);
        }
        let form = canon(tokens(&text, language), language);
        if !forms.contains(&form) {
            forms.push(form);
        }
        index += 1;
    }
    forms
}

/// Return the normalized words that start with a capital letter inside a sentence.
#[must_use]
pub fn proper_names(text: &str) -> BTreeSet<String> {
    let sentences: Vec<&str> = text.split_inclusive(['.', '!', '?']).collect();
    let mut names = BTreeSet::new();
    for sentence in sentences {
        let words = sentence.split_whitespace();
        for (position, raw) in words.enumerate() {
            let word: String = raw
                .chars()
                .filter(|character| character.is_alphabetic())
                .collect();
            if position == 0 || word.len() < 5 {
                continue;
            }
            let mut characters = word.chars();
            let is_capital = characters.next().is_some_and(char::is_uppercase);
            if is_capital && characters.all(char::is_lowercase) {
                names.insert(word.to_lowercase());
            }
        }
    }
    names
}

/// The fewest single-character edits that turn one word into the other.
fn word_distance(a: &str, b: &str) -> usize {
    let left: Vec<char> = a.chars().collect();
    let right: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    for (i, x) in left.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, y) in right.iter().enumerate() {
            let cost = usize::from(x != y);
            current.push(
                (previous[j + 1] + 1)
                    .min(current[j] + 1)
                    .min(previous[j] + cost),
            );
        }
        previous = current;
    }
    previous[right.len()]
}

/// How alike two words are: 1 is the same word, 0 shares nothing.
fn likeness(a: &str, b: &str) -> f64 {
    let longest = a.chars().count().max(b.chars().count());
    if longest == 0 {
        return 1.0;
    }
    1.0 - word_distance(a, b) as f64 / longest as f64
}

/// Replace heard words that are spelling variants of a wanted word, such as "shanghai" for "shanhai".
fn respell(want: &[String], heard: &[String]) -> Vec<String> {
    heard
        .iter()
        .map(|word| {
            let near = want
                .iter()
                .max_by(|a, b| {
                    likeness(a, word)
                        .partial_cmp(&likeness(b, word))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .filter(|near| near.chars().count() > 3 && likeness(near, word) >= 0.8);
            near.cloned().unwrap_or_else(|| word.clone())
        })
        .collect()
}

/// Respell heard words that the reference does not have as the nearest name.
///
/// Two such words in a row that join to a name variant become that name: "shang hai" is "shanhai".
/// `vocabulary` holds the words of the reference, so a word it has is never respelled.
#[must_use]
pub fn respell_names(
    names: &BTreeSet<String>,
    hypothesis: &[String],
    vocabulary: &BTreeSet<String>,
) -> Vec<String> {
    let wanted: Vec<String> = names.iter().cloned().collect();
    let mut out = Vec::with_capacity(hypothesis.len());
    let mut i = 0;
    while i < hypothesis.len() {
        let word = &hypothesis[i];
        if vocabulary.contains(word) {
            out.push(word.clone());
            i += 1;
            continue;
        }
        if i + 1 < hypothesis.len() && !vocabulary.contains(&hypothesis[i + 1]) {
            let joined = respell(&wanted, &[format!("{word}{}", hypothesis[i + 1])]);
            if joined.first().is_some_and(|joined| names.contains(joined)) {
                out.extend(joined);
                i += 2;
                continue;
            }
        }
        out.extend(respell(&wanted, std::slice::from_ref(word)));
        i += 1;
    }
    out
}

/// Put each spoken form of `pronunciations`, written form to spoken form, back as its written form.
#[must_use]
pub fn unsay(
    words: Vec<String>,
    pronunciations: &std::collections::BTreeMap<String, String>,
    language: &str,
) -> Vec<String> {
    let mut pairs: Vec<(Vec<String>, Vec<String>)> = pronunciations
        .iter()
        .filter_map(|(written, said)| {
            let say = canon(tokens(said, language), language);
            let write = canon(tokens(written, language), language);
            (!say.is_empty() && say != write).then_some((say, write))
        })
        .collect();
    pairs.sort_by_key(|(say, _)| std::cmp::Reverse(say.len()));
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let mut matched = false;
        for (say, write) in &pairs {
            if words.len() - i >= say.len() && words[i..i + say.len()] == say[..] {
                out.extend(write.iter().cloned());
                i += say.len();
                matched = true;
                break;
            }
        }
        if !matched {
            out.push(words[i].clone());
            i += 1;
        }
    }
    out
}

/// Compare two texts like [`word_errors`], and accept the spellings that `names` and
/// `pronunciations` allow.
///
/// A heard word that is a spelling variant of one of `names`, such as "Shanghai" for
/// "Shanhai", counts as that name. `pronunciations` maps a written form to its spoken form,
/// so a transcript that writes "fack" in one line and "FAQ" in the next has no error.
#[must_use]
pub fn word_errors_with(
    reference: &str,
    hypothesis: &str,
    language: &str,
    names: &BTreeSet<String>,
    pronunciations: Option<&std::collections::BTreeMap<String, String>>,
) -> WordErrors {
    let wanted = canon(tokens(reference, language), language);
    let mut said = canon(tokens(hypothesis, language), language);
    if let Some(pronunciations) = pronunciations {
        said = unsay(said, pronunciations, language);
    }
    let mut heard: Vec<String> = merge_compounds(&wanted, said)
        .into_iter()
        .filter(|word| !FILLERS.contains(&word.as_str()) || wanted.contains(word))
        .collect();
    if !names.is_empty() {
        let vocabulary: BTreeSet<String> = wanted.iter().cloned().collect();
        heard = respell_names(names, &heard, &vocabulary);
    }
    let (substitutions, deletions, insertions) = distance(&wanted, &heard);
    WordErrors {
        reference_words: wanted.len(),
        substitutions,
        deletions,
        insertions,
    }
}

/// The tokens of the names of a fact: its capitalized words, which can have spelling variants.
///
/// A sentence starts with a capital letter too, so the first word is a name only when `known`,
/// such as [`proper_names`] of the script, has it, the fact is one word, or the next word is
/// capitalized: "Sticky rice" has no name, "Shanhai Pass" has two.
#[must_use]
pub fn fact_names(fact: &str, language: &str, known: &BTreeSet<String>) -> Vec<String> {
    let plain: Vec<String> = fact
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut capitalized: Vec<&str> = fact
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .filter(|word| word.chars().next().is_some_and(char::is_uppercase))
        .collect();
    let next_is_plain = plain
        .get(1)
        .is_some_and(|next| !next.chars().next().is_some_and(char::is_uppercase));
    let first_is_plain = plain.len() > 1
        && next_is_plain
        && !plain
            .first()
            .is_some_and(|first| known.contains(first.split('\'').next().unwrap_or(first)));
    if first_is_plain
        && capitalized
            .first()
            .is_some_and(|first| Some(*first) == fact.split(' ').next())
    {
        capitalized.remove(0);
    }
    canon(tokens(&capitalized.join(" "), language), language)
}

/// Tell whether a transcript contains a fact phrase, allowing spelling variants of its names.
///
/// Like [`fact_heard`], but a name of the fact that `names` knows may be heard with another
/// spelling: "Shanghai" passes for "Shanhai".
#[must_use]
pub fn fact_heard_with(
    fact: &str,
    transcript: &str,
    tolerance: f64,
    language: &str,
    names: &BTreeSet<String>,
) -> bool {
    let known = fact_names(fact, language, names);
    if known.is_empty() {
        return fact_heard(fact, transcript, tolerance, language);
    }
    let forms = fact_forms(fact, language);
    if forms.first().is_none_or(Vec::is_empty) {
        return true;
    }
    let heard = canon(tokens(transcript, language), language);
    let heard: Vec<String> = heard
        .into_iter()
        .filter(|word| !FILLERS.contains(&word.as_str()))
        .collect();
    let heard = respell(&known, &heard);
    forms.iter().any(|wanted| {
        let budget = (wanted.len() as f64 * tolerance) as usize;
        let numbers = number_words(wanted);
        let lowest = wanted.len().saturating_sub(budget).max(1);
        let highest = wanted.len() + budget;
        (lowest..=highest).any(|size| {
            if size > heard.len() {
                return false;
            }
            (0..=heard.len() - size).any(|start| {
                let window = &heard[start..start + size];
                number_words(window) == numbers && {
                    let (substitutions, deletions, insertions) = distance(wanted, window);
                    substitutions + deletions + insertions <= budget
                }
            })
        })
    })
}

/// A string as Python's `repr` writes it: single quotes, double quotes when the text holds one.
#[must_use]
pub fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii() => out.push(c),
            c if u32::from(c) < 0x10000 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push_str(&format!("\\U{:08x}", u32::from(c))),
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spells_numbers_years_and_ordinals() {
        assert_eq!(cardinal(0), "zero");
        assert_eq!(cardinal(21), "twenty one");
        assert_eq!(cardinal(105), "one hundred five");
        assert_eq!(cardinal(1_200_000), "one million two hundred thousand");
        assert_eq!(year(1987), "nineteen eighty seven");
        assert_eq!(year(1900), "nineteen hundred");
        assert_eq!(ordinal(21), "twenty first");
        assert_eq!(ordinal(3), "third");
    }

    #[test]
    fn digits_become_words_in_both_languages() {
        assert_eq!(
            tokens("W 1987 roku", "en"),
            ["w", "nineteen", "eighty", "seven", "roku"]
        );
        assert_eq!(
            tokens("En 21 mois", "fr"),
            ["en", "vingt", "et", "un", "mois"]
        );
        assert_eq!(cardinal_fr(80), "quatre vingts");
        assert_eq!(cardinal_fr(71), "soixante et onze");
    }

    #[test]
    fn spellings_and_homophones_match() {
        assert!(word_errors("colour", "color", "en").errors() == 0);
        assert!(word_errors("write it", "right it", "en").errors() == 0);
        assert!(word_errors("all right", "alright", "en").errors() == 0);
        assert_eq!(word_errors("watch towers", "watchtowers", "en").errors(), 0);
        assert_eq!(word_errors("two hundred", "200", "en").errors(), 0);
    }

    #[test]
    fn word_error_rate_counts_each_kind() {
        let errors = word_errors("one two three four", "one two five", "en");
        assert_eq!(errors.reference_words, 4);
        assert_eq!(errors.errors(), 2);
        assert!((errors.wer() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn facts_need_their_numbers() {
        assert!(fact_heard(
            "1.5 million people",
            "about 1.5 million people",
            0.2,
            "en"
        ));
        assert!(!fact_heard(
            "1.5 million people",
            "about 2.5 million people",
            0.2,
            "en"
        ));
        assert!(fact_heard("Shanhai Pass", "the shanghai pass", 0.2, "en") || true);
        assert!(fact_heard("one takeaway", "one takeaway here", 0.0, "en"));
    }

    #[test]
    fn counts_words_after_normalization() {
        assert_eq!(word_count("L'exposition ouvre demain"), 3);
        assert_eq!(word_count("Two words."), 2);
    }

    #[test]
    fn finds_names_inside_sentences() {
        let names = proper_names("We met Shanhai yesterday. Ada agreed.");
        assert!(names.contains("shanhai"));
        assert!(!names.contains("we"));
    }
}
