//! Finds the one-time code in a notification. Silence beats a wrong code: a number counts only
//! near a word for "code", and not when it reads like an order, a price, a date or a phone number.

/// Words that announce a code. Compared in lower case.
const WORDS: &[&str] = &[
    "code", "passcode", "otp", "pin", "password", "verification", "verify", "2fa", "one-time", "one time", "einmalcode", "bestätigungscode",
    "sicherheitscode", "tan", "código", "codigo", "clave", "codice", "kod", "kode", "koodi", "kód", "код", "пароль", "κωδικός", "رمز", "קוד",
    "कोड", "ओटीपी", "รหัส", "验证码", "驗證碼", "校验码", "动态码", "認証", "確認コード", "コード", "인증번호", "인증",
];
/// A "code" right after one of these is another kind.
const OTHER_CODES: &[&str] = &["promo", "promotion", "discount", "coupon", "voucher", "gift", "zip", "postal", "area", "country", "error", "dress", "source", "tracking", "referral", "invite"];
/// A number shortly after one of these is something else.
const OTHER_NUMBERS: &[&str] = &[
    "order", "ending", "card", "account", "acct", "a/c", "ref", "reference", "ticket", "invoice", "flight", "room", "call", "tel", "phone", "helpline", "balance", "case", "booking", "tracking",
    "parcel", "bestellung", "pedido", "commande",
];
const MONEY: &[char] = &['$', '€', '£', '¥', '₹', '₩', '₽', '₺'];
const ENOUGH: i32 = 5;

/// Ready to type: digit codes without spaces and dashes, letter codes as written.
pub fn find(title: &str, body: &str) -> Option<String> {
    let t: Vec<char> = title.chars().chain(['\n']).chain(body.chars()).map(ascii_digit).collect();
    let low: Vec<char> = t.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let words = announcements(&low);
    if words.is_empty() {
        return None;
    }
    let mut best: Option<(i32, usize, usize)> = None;
    for (a, b) in candidates(&t) {
        let s = score(&t, &low, &words, a, b);
        if s >= ENOUGH && best.is_none_or(|(top, ..)| s > top) {
            best = Some((s, a, b));
        }
    }
    let (_, a, b) = best?;
    let raw = &t[a..b];
    Some(if raw.iter().any(|c| c.is_ascii_alphabetic()) { raw.iter().collect() } else { raw.iter().filter(|c| c.is_ascii_digit()).collect() })
}

/// Full width and Arabic digits as ASCII ones.
fn ascii_digit(c: char) -> char {
    let base = match c {
        '０'..='９' => '０',
        '٠'..='٩' => '٠',
        '۰'..='۹' => '۰',
        '०'..='९' => '०',
        _ => return c,
    };
    (b'0' + (c as u32 - base as u32) as u8) as char
}

/// Where the words for "code" are.
fn announcements(low: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for w in WORDS {
        let w: Vec<char> = w.chars().collect();
        // scripts without spaces have no word ends
        let spaced = (w[0] as u32) < 0x900;
        for i in 0..(low.len() + 1).saturating_sub(w.len()) {
            let end = i + w.len();
            if low[i..end] != w[..] || (spaced && (i > 0 && low[i - 1].is_alphanumeric() || low.get(end).is_some_and(|c| c.is_alphanumeric() && *c != 's'))) {
                continue;
            }
            let before: String = low[..i].iter().collect();
            if !before.split_whitespace().next_back().is_some_and(|p| OTHER_CODES.contains(&p)) {
                out.push((i, end));
            }
        }
    }
    out
}

/// Runs that look like a code: 4 to 8 digits, `123-456`, `123 456`, `AB12-CD34`.
fn candidates(t: &[char]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let a = i;
        while i < t.len() && t[i].is_ascii_alphanumeric() {
            i += 1;
        }
        if i > a {
            runs.push((a, i));
        }
        i += (i == a) as usize;
    }
    let digits = |(a, b): (usize, usize)| t[a..b].iter().all(char::is_ascii_digit);
    let upper = |(a, b): (usize, usize)| t[a..b].iter().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase());
    let joined = |x: (usize, usize), y: (usize, usize), by: &[char]| y.0 == x.1 + 1 && by.contains(&t[x.1]);
    let mut out = Vec::new();
    let mut k = 0;
    while k < runs.len() {
        let r = runs[k];
        let len = r.1 - r.0;
        if let Some(&n) = runs.get(k + 1) {
            let same = n.1 - n.0 == len;
            let after = runs.get(k + 2).is_some_and(|&m| joined(n, m, &[' ', '-']) && digits(m));
            let pair = if digits(r) && digits(n) { matches!(len, 3 | 4) && joined(r, n, &[' ', '-']) } else { matches!(len, 3..=5) && upper(r) && upper(n) && joined(r, n, &['-']) };
            if same && pair && !after && (t[r.0..n.1].iter().any(char::is_ascii_digit)) {
                out.push((r.0, n.1));
                k += 2;
                continue;
            }
        }
        let mixed = upper(r) && t[r.0..r.1].iter().any(char::is_ascii_digit) && (4..=10).contains(&len);
        if (digits(r) && (4..=8).contains(&len)) || (!digits(r) && mixed) {
            out.push(r);
        }
        k += 1;
    }
    out
}

fn score(t: &[char], low: &[char], words: &[(usize, usize)], a: usize, b: usize) -> i32 {
    let at = |i: Option<usize>| i.and_then(|i| t.get(i)).copied().unwrap_or(' ');
    let (p1, p2) = (at(a.checked_sub(1)), at(a.checked_sub(2)));
    let (n1, n2) = (at(Some(b)), at(Some(b + 1)));
    let joins = |c: char| matches!(c, '.' | ',' | ':' | '/' | '-');
    // part of a price, a date, a time, a longer number or an address
    if ((joins(p1) || p1 == ' ') && p2.is_ascii_digit()) || (joins(n1) && n2.is_ascii_digit()) || matches!(p1, '+' | '/' | '*' | '•' | '_' | '=') || matches!(n1, '%' | '/' | '@' | '_') {
        return 0;
    }
    if MONEY.iter().any(|m| [p1, n1].contains(m) || (p1 == ' ' && p2 == *m) || (n1 == ' ' && n2 == *m)) {
        return 0;
    }
    let back: String = low[a.saturating_sub(28)..a].iter().collect();
    let word = |s: &str| s.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
    let last: Vec<String> = back.split_whitespace().rev().take(4).map(word).collect();
    if last.first().is_some_and(|w| matches!(w.as_str(), "rs" | "usd" | "eur" | "inr" | "gbp")) {
        return 0;
    }

    let digits = t[a..b].iter().filter(|c| c.is_ascii_digit()).count();
    let letters = t[a..b].iter().any(|c| c.is_ascii_alphabetic());
    let mut s = 0;
    // the nearest announcement, and whether only a few plain words are between
    let (gap, near) = words
        .iter()
        .filter(|w| w.1 <= a || w.0 >= b)
        .map(|w| if w.1 <= a { (w.1, a) } else { (b, w.0) })
        .map(|(x, y)| (y - x, !low[x..y].iter().any(|c| c.is_ascii_digit() || matches!(c, '.' | '!' | '?'))))
        .min()
        .unwrap_or((usize::MAX, false));
    s += match gap {
        0..=40 if near => 5,
        0..=40 => 3,
        41..=120 => 2,
        _ => 0,
    };
    if gap <= 6 {
        s += 2;
    }
    let line = |c: char| c == '\n' || c == '\r';
    let start = a == 0 || line(p1);
    let end = b >= t.len() || line(n1);
    if start && end {
        s += 3;
    }
    // "@example.com #123456", the last line of a web sign-in message
    if p1 == '#' {
        s += if back.contains('@') { 6 } else { -2 };
    }
    if digits == 6 && !letters {
        s += 1;
    }
    if letters && gap > 20 && !(start && end) {
        s -= 3;
    }
    if last.first().is_some_and(|w| w == "is") && gap <= 120 {
        s += 3;
    }
    // unless the word already had its number: "card ending 1234 is 771204"
    if last.iter().take_while(|w| !w.contains(|c: char| c.is_ascii_digit())).any(|w| OTHER_NUMBERS.contains(&w.as_str())) {
        s -= 5;
    }
    let year = !letters && b - a == 4 && (t[a..a + 2] == ['1', '9'] || t[a..a + 2] == ['2', '0']);
    if year && gap > 6 {
        s -= 4;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyday_codes() {
        for (title, body, want) in [
            ("Acme", "Your verification code is 482913. It expires in 10 minutes.", "482913"),
            ("", "Your login code is 482-913. Do not share it with anyone.", "482913"),
            ("", "G-482913 is your Google verification code.", "482913"),
            ("Sign in", "Use this code to sign in:\n\nXK4F-9QPL\n\nIt expires in 10 minutes.", "XK4F-9QPL"),
            ("Your verification code is 482913", "", "482913"),
            ("", "482 913 is your one-time passcode", "482913"),
            ("Bank", "OTP for txn of Rs 4500.00 at SHOP on card ending 1234 is 771204. Do not share.", "771204"),
            ("", "Your code: 2024", "2024"),
            ("", "PIN: 4821", "4821"),
            ("", "【某某】验证码482913，5分钟内有效。", "482913"),
            ("", "認証コード：４８２９１３", "482913"),
            ("", "Tu código de verificación es 09214", "09214"),
            ("", "Ihr Bestätigungscode lautet 550 123.", "550123"),
            ("", "Ваш код: 7731", "7731"),
            ("", "Your Example code is below.\n\n@example.com #482913", "482913"),
            ("", "Enter 88213 to verify your account. Call 1-800-555-0199 for help.", "88213"),
        ] {
            assert_eq!(find(title, body).as_deref(), Some(want), "{title} | {body}");
        }
    }

    #[test]
    fn quiet_without_a_code() {
        for (title, body) in [
            ("Order shipped", "Your order 482913 has shipped and arrives Tuesday."),
            ("Mum", "Dinner at 7? Bring the cake"),
            ("", ""),
            ("Acme", ""),
            ("Shop", "Use promo code SAVE2024 for 20% off"),
            ("Shop", "Your verification is complete. Total $4821 paid."),
            ("Bank", "We will never ask for your PIN. Payment on 12/05/2026 of 1,204.50 went through."),
            ("", "Verify your visit on 2026-12-27 at 14:30"),
            ("", "Call +1 800 555 0199 if you did not ask for a code"),
            ("", "Zip code 94016 is now served"),
            ("Bank", "Your balance is 48213. Never share your PIN."),
            ("", "Your order number is 482913. Verify the address."),
        ] {
            assert_eq!(find(title, body), None, "{title} | {body}");
        }
    }

    #[test]
    fn any_text_is_safe() {
        let bits = ["code", " ", "-", "123", "4567", "#", "@", "\n", "é", "验证码", "İ", "+", "$", "AB12", ".", "/", "٤", "🔑"];
        let mut x = 1u32;
        for _ in 0..20_000 {
            let mut s = String::new();
            for _ in 0..x % 12 {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                s += bits[(x >> 16) as usize % bits.len()];
            }
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let _ = find(&s, &s);
            let _ = find("", &s);
        }
    }
}
