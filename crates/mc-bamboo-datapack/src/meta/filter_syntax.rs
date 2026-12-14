//! 资源键只含 ASCII。把字符类、转义、内嵌标志和属性名转换成同一字符集上的等价模式。
//! 两种方言含义不同又无法等价改写的写法返回错误。
//!
//! Resource keys are ASCII. Translate classes, escapes, inline flags and named properties
//! to equivalent patterns over that alphabet. Constructs whose meanings differ between the
//! dialects and cannot be rewritten are errors.

use std::borrow::Cow;

type Fail = &'static str;

/// `iterations` 为真时把带占有量词的组每一轮都包成原子组：`Pattern.Curly` 逐轮调用
/// 组的匹配，一轮匹配上就不再回头换分支，凑不够最少次数也不换。
///
/// With `iterations`, each round of a possessively quantified group becomes atomic:
/// `Pattern.Curly` matches the group round by round and never reconsiders a finished round,
/// not even to reach the minimum count.
pub(super) fn translate(text: &str, iterations: bool) -> Result<Cow<'_, str>, Fail> {
    if !iterations && !text.contains(['[', '\\']) && !text.contains("(?") {
        return Ok(Cow::Borrowed(text));
    }
    let mut scan = Scan {
        src: unquote(&text.chars().collect::<Vec<_>>()),
        pos: 0,
        out: String::with_capacity(text.len() + 16),
        groups: Vec::new(),
    };
    while let Some(ch) = scan.peek(0) {
        match ch {
            '\\' => scan.escape()?,
            '[' => scan.class()?,
            '(' if scan.peek(1) == Some('?') => scan.group()?,
            '(' => {
                scan.groups.push(scan.out.len());
                scan.out.push('(');
                scan.pos += 1;
            }
            ')' => {
                scan.out.push(')');
                scan.pos += 1;
                if let Some(start) = scan.groups.pop()
                    && iterations
                    && scan.possessive()
                {
                    scan.out.insert_str(start, "(?>");
                    scan.out.push(')');
                }
            }
            _ => {
                scan.out.push(ch);
                scan.pos += 1;
            }
        }
    }
    Ok(Cow::Owned(scan.out))
}

/// `Pattern.RemoveQEQuoting`：解析前先把 `\Q…\E` 里的字符改写成逐个转义。
///
/// `Pattern.RemoveQEQuoting`: quoted text becomes individually escaped characters before parsing.
fn unquote(src: &[char]) -> Vec<char> {
    let len = src.len();
    let at = |i: usize| src.get(i).copied().unwrap_or('\0');
    let mut i = 0;
    while i + 1 < len {
        if src[i] != '\\' {
            i += 1;
        } else if src[i + 1] != 'Q' {
            i += 2;
        } else {
            break;
        }
    }
    if i + 1 >= len {
        return src.to_vec();
    }
    let mut out = src[..i].to_vec();
    i += 2;
    let (mut quoted, mut begin) = (true, true);
    while i < len {
        let c = src[i];
        i += 1;
        if !c.is_ascii() || c.is_ascii_alphabetic() {
            out.push(c);
        } else if c.is_ascii_digit() {
            if begin {
                out.extend(['\\', 'x', '3']);
            }
            out.push(c);
        } else if c != '\\' {
            if quoted {
                out.push('\\');
            }
            out.push(c);
        } else if quoted {
            if at(i) == 'E' {
                i += 1;
                quoted = false;
            } else {
                out.extend(['\\', '\\']);
            }
        } else if at(i) == 'Q' {
            i += 1;
            quoted = true;
            begin = true;
            continue;
        } else {
            out.push(c);
            if i != len {
                out.push(src[i]);
                i += 1;
            }
        }
        begin = false;
    }
    out
}

/// 类里的一个元素：单个字符，或已经写成目标语法的字符集。
///
/// One class element: a single character, or a set already written in the target syntax.
enum Atom {
    Char(u32),
    Set(String),
}

/// `&&` 右操作数到目前为止的形状。
///
/// The shape of the right operand of `&&` so far.
#[derive(Clone, Copy, PartialEq)]
enum Operand {
    Empty,
    Brackets,
    Mixed,
    Plain,
}

struct Scan {
    src: Vec<char>,
    pos: usize,
    out: String,
    /// 尚未闭合的组在 `out` 里的起点。
    ///
    /// Where each group that is still open starts in `out`.
    groups: Vec<usize>,
}

impl Scan {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.pos + ahead).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek(0)?;
        self.pos += 1;
        Some(ch)
    }

    /// 当前位置是不是一个带 `+` 后缀的量词。
    ///
    /// Whether a quantifier with a `+` suffix starts here.
    fn possessive(&self) -> bool {
        let end = match self.peek(0) {
            Some('*' | '+' | '?') => 1,
            Some('{') => {
                let Some(close) = (1..).map_while(|i| self.peek(i)).position(|ch| ch == '}') else {
                    return false;
                };
                if !(1..=close).all(|i| matches!(self.peek(i), Some('0'..='9' | ','))) {
                    return false;
                }
                close + 2
            }
            _ => return false,
        };
        self.peek(end) == Some('+')
    }

    fn literal(out: &mut String, code: u32) {
        match char::from_u32(code) {
            Some(ch) if !ch.is_ascii() => out.push(ch),
            Some(_) => out.push_str(&format!(r"\x{code:02x}")),
            // 代理码位不是字符，交给编译器报错。
            // A surrogate is no character. Leave the error to the compiler.
            None => out.push_str(&format!(r"\x{{{code:x}}}")),
        }
    }

    /// 类外的转义。`pos` 在反斜杠上。
    ///
    /// An escape outside classes. `pos` is at the backslash.
    fn escape(&mut self) -> Result<(), Fail> {
        let Some(escape) = self.peek(1) else {
            self.out.push('\\');
            self.pos += 1;
            return Ok(());
        };
        self.pos += 2;
        match escape {
            'p' | 'P' => {
                let set = self.property(escape == 'P')?;
                self.out.push_str(&set);
            }
            'h' => self.out.push_str(r"[\x09\x20]"),
            'H' => self.out.push_str(r"[^\x09\x20]"),
            'v' => self.out.push_str(r"[\x0a-\x0d]"),
            'V' => self.out.push_str(r"[^\x0a-\x0d]"),
            // 资源键里没有行结束符：`\Z` 就是输入末尾，`find` 的 `\G` 就是输入开头。
            // Keys hold no line terminators, so `\Z` is the end of input, and `\G` in a find
            // is its start.
            'Z' => self.out.push_str(r"\z"),
            'G' => self.out.push_str(r"\A"),
            'R' => self.out.push_str(r"(?:\x0d\x0a|[\x0a-\x0d])"),
            'X' => self.out.push_str(r"(?:\x0d\x0a|(?s:.))"),
            'b' if self.peek(0) == Some('{') => match self.peek(1) {
                // 只有 `\b{g}`。ASCII 字符之间处处是字素边界。
                // Only `\b{g}` exists. Every position between ASCII characters is a boundary.
                Some('g') if self.peek(2) == Some('}') => {
                    self.pos += 3;
                    self.out.push_str("(?:)");
                }
                // 其余带名字的边界只有目标方言才有。数字开头的是普通的重复次数。
                // Other named boundaries exist in the target dialect only. A digit starts a
                // plain repetition count.
                Some(ch) if ch.is_ascii_alphabetic() || ch == '-' => {
                    return Err("unknown boundary type");
                }
                _ => self.out.push_str(r"\b"),
            },
            'u' if self.peek(0) == Some('{') => return Err("braced \\u escapes do not exist"),
            'U' | 'N' => return Err("unsupported escape"),
            'e' | 'c' | '0' => {
                self.pos -= 1;
                let code = self.code()?;
                Self::literal(&mut self.out, code);
            }
            _ if escape.is_ascii_alphanumeric() => {
                self.out.push('\\');
                self.out.push(escape);
            }
            // 非字母数字的转义一律是字面量，包括目标方言另有含义的 `\<` 和 `\>`。
            // An escaped non-alphanumeric is always a literal, including `\<` and `\>`,
            // which mean something else in the target dialect.
            _ => Self::literal(&mut self.out, escape as u32),
        }
        Ok(())
    }

    /// `Pattern.escape` 里返回码点的那些转义。`pos` 在转义字母上。
    ///
    /// The escapes of `Pattern.escape` that yield a code point. `pos` is at the escape letter.
    fn code(&mut self) -> Result<u32, Fail> {
        let digit = |ch: Option<char>, radix| ch.and_then(|ch| ch.to_digit(radix));
        match self.bump().ok_or("dangling escape")? {
            '0' => {
                // `Pattern.o`：`\0n`、`\0nn`、`\0mnn`（m 不超过 3）。
                // `Pattern.o`: `\0n`, `\0nn` and `\0mnn` with m at most 3.
                let first = digit(self.peek(0), 8).ok_or("illegal octal escape")?;
                self.pos += 1;
                let Some(second) = digit(self.peek(0), 8) else {
                    return Ok(first);
                };
                self.pos += 1;
                match digit(self.peek(0), 8) {
                    Some(third) if first <= 3 => {
                        self.pos += 1;
                        Ok(first * 64 + second * 8 + third)
                    }
                    _ => Ok(first * 8 + second),
                }
            }
            'a' => Ok(7),
            'e' => Ok(0x1b),
            'f' => Ok(0x0c),
            'n' => Ok(0x0a),
            'r' => Ok(0x0d),
            't' => Ok(0x09),
            'c' => Ok(self.bump().ok_or("illegal control escape")? as u32 ^ 64),
            'x' if self.peek(0) == Some('{') => {
                self.pos += 1;
                let mut code = 0_u32;
                let mut digits = 0;
                loop {
                    match self.bump() {
                        Some('}') if digits != 0 => break,
                        Some(ch) => {
                            let value = ch.to_digit(16).ok_or("illegal hexadecimal escape")?;
                            code =
                                code.checked_mul(16).ok_or("hexadecimal escape too big")? + value;
                            digits += 1;
                        }
                        None => return Err("unclosed hexadecimal escape"),
                    }
                }
                if code > 0x10_ffff {
                    return Err("hexadecimal escape too big");
                }
                Ok(code)
            }
            letter @ ('x' | 'u') => {
                let mut code = 0;
                for _ in 0..if letter == 'x' { 2 } else { 4 } {
                    code =
                        code * 16 + digit(self.bump(), 16).ok_or("illegal hexadecimal escape")?;
                }
                Ok(code)
            }
            ch if ch.is_ascii_alphanumeric() => Err("illegal escape in a character class"),
            ch => Ok(ch as u32),
        }
    }

    /// `\p` 之后的属性名，写成一个完整的字符类。
    ///
    /// The property name after `\p`, written as a complete class.
    fn property(&mut self, negated: bool) -> Result<String, Fail> {
        let raw = |name: &str| format!(r"\{}{name}", if negated { 'P' } else { 'p' });
        if self.peek(0) != Some('{') {
            let letter = self.bump().ok_or("dangling property escape")?;
            return Ok(raw(&letter.to_string()));
        }
        let start = self.pos + 1;
        let end = (start..self.src.len())
            .find(|&i| self.src[i] == '}')
            .ok_or("unclosed character family")?;
        let name: String = self.src[start..end].iter().collect();
        self.pos = end + 1;
        Ok(match property(&name) {
            Some(class) => format!("[{}{class}]", if negated { "^" } else { "" }),
            None => raw(&format!("{{{name}}}")),
        })
    }

    /// `Pattern.clazz`。`pos` 在左方括号上。单个字符一律写成十六进制，
    /// 目标方言的类运算符就不会被误读。
    ///
    /// `Pattern.clazz`. `pos` is at the opening bracket. Single characters are always written
    /// in hexadecimal so no class operator of the target dialect can be misread.
    fn class(&mut self) -> Result<(), Fail> {
        self.pos += 1;
        self.out.push('[');
        if self.peek(0) == Some('^') {
            self.pos += 1;
            self.out.push('^');
        }
        // `&&` 右边先并起方括号类；遇到别的元素就把余下部分连同后面的 `&&` 整个当作右操作数。
        // 目标方言的 `&&` 优先级最低，所以「方括号、其他元素、再一个 `&&`」无法照写。
        //
        // The right side of `&&` unions bracketed classes, but any other element makes the whole
        // rest, later `&&` included, the right operand. `&&` binds loosest in the target dialect,
        // so brackets, another element and then a further `&&` cannot be written down.
        let mut any = false;
        let mut operand = Operand::Plain;
        loop {
            match self.peek(0).ok_or("unclosed character class")? {
                '[' => {
                    self.class()?;
                    if operand == Operand::Empty {
                        operand = Operand::Brackets;
                    }
                }
                ']' if any => {
                    self.pos += 1;
                    self.out.push(']');
                    return Ok(());
                }
                '&' if self.peek(1) == Some('&') => {
                    self.pos += 2;
                    if !any || matches!(self.peek(0), Some(']' | '&') | None) {
                        return Err("class intersection without an operand");
                    }
                    if operand == Operand::Mixed {
                        return Err("class intersection after mixed operands");
                    }
                    self.out.push_str("&&");
                    operand = Operand::Empty;
                    continue;
                }
                _ => {
                    self.element()?;
                    operand = match operand {
                        Operand::Empty => Operand::Plain,
                        Operand::Brackets => Operand::Mixed,
                        other => other,
                    };
                }
            }
            any = true;
        }
    }

    /// `Pattern.range`：一个字符、一段范围或一个字符集转义。
    ///
    /// `Pattern.range`: one character, one range or one set escape.
    fn element(&mut self) -> Result<(), Fail> {
        let low = match self.atom(true)? {
            Atom::Char(code) => code,
            Atom::Set(set) => {
                self.out.push_str(&set);
                return Ok(());
            }
        };
        Self::literal(&mut self.out, low);
        // 连字符后面是方括号时它是下一个元素的开头。
        // A hyphen before a bracket starts the next element instead.
        if self.peek(0) != Some('-') || matches!(self.peek(1), Some('[' | ']') | None) {
            return Ok(());
        }
        self.pos += 1;
        let Atom::Char(high) = self.atom(false)? else {
            return Err("illegal character range");
        };
        if high < low {
            return Err("illegal character range");
        }
        self.out.push('-');
        Self::literal(&mut self.out, high);
        Ok(())
    }

    fn atom(&mut self, first: bool) -> Result<Atom, Fail> {
        let ch = self.bump().ok_or("unclosed character class")?;
        if ch != '\\' {
            return Ok(Atom::Char(ch as u32));
        }
        let escape = self.peek(0).ok_or("dangling escape")?;
        let set = match escape {
            'p' | 'P' if first => {
                self.pos += 1;
                self.property(escape == 'P')?
            }
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => format!(r"\{escape}"),
            'h' => r"[\x09\x20]".to_owned(),
            'H' => r"[^\x09\x20]".to_owned(),
            // `\v` 后面紧跟连字符时是垂直制表符这一个字符。
            // `\v` directly before a hyphen is the single vertical tab character.
            'v' if self.peek(1) == Some('-') || !first => {
                self.pos += 1;
                return Ok(Atom::Char(0x0b));
            }
            'v' => r"[\x0a-\x0d]".to_owned(),
            'V' => r"[^\x0a-\x0d]".to_owned(),
            _ => return self.code().map(Atom::Char),
        };
        if !matches!(escape, 'p' | 'P') {
            self.pos += 1;
        }
        Ok(Atom::Set(set))
    }

    /// `(?` 开头的组。内嵌标志里 `d`、`u`、`U`、`c` 在 ASCII 资源键上没有作用，去掉；
    /// 目标方言里这几个字母另有含义。
    ///
    /// A group opening with `(?`. The inline flags `d`, `u`, `U` and `c` change nothing over
    /// ASCII keys and are dropped; the target dialect gives those letters other meanings.
    fn group(&mut self) -> Result<(), Fail> {
        let start = self.out.len();
        match self.peek(2) {
            Some('P') => return Err("unknown group type"),
            Some('<' | '=' | '!' | ':' | '>' | '#' | '\'') | None => {
                self.groups.push(start);
                self.out.push_str("(?");
                self.pos += 2;
                return Ok(());
            }
            _ => {}
        }
        self.pos += 2;
        let mut flags = [String::new(), String::new()];
        let mut off = 0;
        let close = loop {
            match self.bump() {
                Some('-') if off == 0 => off = 1,
                Some(flag @ ('i' | 'm' | 's' | 'x')) => flags[off].push(flag),
                Some('d' | 'u' | 'U' | 'c') => {}
                Some(close @ (')' | ':')) => break close,
                _ => return Err("unknown inline modifier"),
            }
        };
        let [on, off] = flags;
        if close == ':' {
            self.groups.push(start);
        }
        match (close, on.is_empty() && off.is_empty()) {
            // 标志组后面不能跟量词，去掉标志组以后量词不能落到前一个元素上。
            // No quantifier may follow a flag group. Once the group is dropped, the quantifier
            // must not fall onto the element before it.
            (')', true) if matches!(self.peek(0), Some('*' | '+' | '?' | '{')) => {
                return Err("quantifier after inline flags");
            }
            (')', true) => {}
            (_, true) => self.out.push_str("(?:"),
            _ => {
                self.out.push_str("(?");
                self.out.push_str(&on);
                if !off.is_empty() {
                    self.out.push('-');
                    self.out.push_str(&off);
                }
                self.out.push(close);
            }
        }
        Ok(())
    }
}

fn property(name: &str) -> Option<&'static str> {
    // 区块名不分大小写，空格和下划线可有可无。ASCII 只属于基本拉丁区块。
    // Block names ignore case, spaces and underscores. ASCII lies in Basic Latin alone.
    let block = name
        .strip_prefix("In")
        .or_else(|| name.strip_prefix("block="))
        .or_else(|| name.strip_prefix("blk="));
    if let Some(block) = block {
        let block: String = block
            .chars()
            .filter(|ch| !matches!(ch, ' ' | '_'))
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        return (block == "basiclatin").then_some(r"\x00-\x7f");
    }
    Some(match name {
        "Lower" | "javaLowerCase" => "a-z",
        "Upper" | "javaUpperCase" => "A-Z",
        "Alpha" | "javaLetter" | "javaAlphabetic" | "javaUnicodeIdentifierStart" => "A-Za-z",
        "Digit" | "javaDigit" => "0-9",
        "Alnum" | "javaLetterOrDigit" | "LD" => "A-Za-z0-9",
        "XDigit" => "A-Fa-f0-9",
        "ASCII" | "javaDefined" => r"\x00-\x7f",
        "Punct" => r"\x21-\x2f\x3a-\x40\x5b-\x60\x7b-\x7e",
        "Graph" => r"\x21-\x7e",
        "Print" => r"\x20-\x7e",
        "Blank" => r"\x09\x20",
        "Cntrl" | "javaISOControl" => r"\x00-\x1f\x7f",
        "Space" | "javaWhitespace" => r"\x09-\x0d\x20",
        "javaSpaceChar" => r"\x20",
        "javaJavaIdentifierStart" => "A-Za-z_$",
        "javaJavaIdentifierPart" => "A-Za-z0-9_$",
        "javaUnicodeIdentifierPart" => "A-Za-z0-9_",
        "javaMirrored" => r"\x28\x29\x3c\x3e\x5b\x5d\x7b\x7d",
        "javaIdentifierIgnorable" => r"\x00-\x08\x0e-\x1b\x7f",
        // ASCII 里没有这两类字符，写成空交集。
        // No ASCII character has either property. Write an empty intersection.
        "javaTitleCase" | "javaIdeographic" => r"\x00&&\x01",
        _ => return None,
    })
}
