use rot_calculate::config::Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Insert(&'static str),
    Clear,
    Back,
    Enter,
}

pub struct Key {
    pub label: &'static str,
    pub act: Act,
}

pub const COLUMNS: usize = 5;

const fn k(label: &'static str, text: &'static str) -> Key {
    Key {
        label,
        act: Act::Insert(text),
    }
}

const fn act(label: &'static str, act: Act) -> Key {
    Key { label, act }
}

fn basic() -> Vec<Key> {
    vec![
        act("C", Act::Clear),
        k("(", "("),
        k(")", ")"),
        act("\u{232b}", Act::Back),
        k("\u{f7}", "/"),
        k("7", "7"),
        k("8", "8"),
        k("9", "9"),
        k("\u{d7}", "*"),
        k("%", "%"),
        k("4", "4"),
        k("5", "5"),
        k("6", "6"),
        k("\u{2212}", "-"),
        k("^", "^"),
        k("1", "1"),
        k("2", "2"),
        k("3", "3"),
        k("+", "+"),
        k("\u{221a}", "sqrt("),
        k("0", "0"),
        k(".", "."),
        k("ans", "ans"),
        k(",", ", "),
        act("=", Act::Enter),
    ]
}

fn scientific() -> Vec<Key> {
    let mut v = vec![
        k("sin", "sin("),
        k("cos", "cos("),
        k("tan", "tan("),
        k("ln", "ln("),
        k("log", "log("),
        k("asin", "asin("),
        k("acos", "acos("),
        k("atan", "atan("),
        k("exp", "exp("),
        k("x!", "!"),
        k("\u{3c0}", "pi"),
        k("e", "e"),
        k("x\u{b2}", "^2"),
        k("abs", "abs("),
        k("1/x", "1/("),
    ];
    v.extend(basic());
    v
}

fn programmer() -> Vec<Key> {
    let mut v = vec![
        k("A", "A"),
        k("B", "B"),
        k("C", "C"),
        k("D", "D"),
        k("E", "E"),
        k("F", "F"),
        k("0x", "0x"),
        k("<<", " << "),
        k(">>", " >> "),
        k("~", "~"),
        k("&", " & "),
        k("|", " | "),
        k("xor", " xor "),
        k("mod", " mod "),
        k("rol", "rol("),
        k("hex", " -> hex"),
        k("dec", " -> dec"),
        k("oct", " -> oct"),
        k("bin", " -> bin"),
        k("popcnt", "popcount("),
    ];
    v.extend(basic());
    v
}

fn financial() -> Vec<Key> {
    let mut v = vec![
        k("pmt", "pmt("),
        k("pv", "pv("),
        k("fv", "fv("),
        k("nper", "nper("),
        k("rate", "rate("),
        k("npv", "npv("),
        k("irr", "irr("),
        k("sln", "sln("),
        k("syd", "syd("),
        k("ddb", "ddb("),
        k("effect", "effect("),
        k("nominal", "nominal("),
        k("round", "round("),
        k("sum", "sum("),
        k("avg", "avg("),
    ];
    v.extend(basic());
    v
}

pub fn keys(mode: Mode) -> Vec<Key> {
    match mode {
        Mode::Basic => basic(),
        Mode::Scientific => scientific(),
        Mode::Programmer => programmer(),
        Mode::Financial => financial(),
    }
}
