//! `.mcfunction` 的行处理和宏模板（官方 `CommandFunction.fromLines`、`StringTemplate`）。
//!
//! 这里只把文件拆成「命令行」和「宏行」；命令本身由调用方用命令树解析。
//!
//! Line handling and macro templates of `.mcfunction` files (official
//! `CommandFunction.fromLines` and `StringTemplate`).
//!
//! This only splits a file into command lines and macro lines; the caller parses the
//! commands with the command tree.

/// 函数所在的目录和扩展名（官方 `ServerFunctionLibrary.LISTER`）。
///
/// The directory and extension of functions (official `ServerFunctionLibrary.LISTER`).
pub const DIRECTORY: &str = "function";
pub const EXTENSION: &str = ".mcfunction";

/// 函数标签所在的目录（官方 `Registries.tagsDirPath(TYPE_KEY)`）。
///
/// The directory of function tags (official `Registries.tagsDirPath(TYPE_KEY)`).
pub const TAG_DIRECTORY: &str = "tags/function";

/// 官方 `CommandFunction.checkCommandLineLength` 的上限（UTF-16 单元数）。
///
/// The limit of official `CommandFunction.checkCommandLineLength` (UTF-16 units).
pub const MAX_LINE_LENGTH: usize = 2_000_000;

/// 一条逻辑行（续行已经接好）。`number` 是它开始的那一行，从 1 数。
///
/// One logical line (continuations already joined). `number` is the 1-based line it
/// starts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub number: usize,
    pub kind: LineKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineKind {
    Command(String),
    /// 宏行，开头的 `$` 已经去掉。
    ///
    /// A macro line without its leading `$`.
    Macro(Template),
}

/// 官方 `BufferedReader.lines()`：按 `\n`、`\r`、`\r\n` 断行。
///
/// Official `BufferedReader.lines()`: breaks on `\n`, `\r` and `\r\n`.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(['\n', '\r']).unwrap_or(rest.len());
        lines.push(&rest[..end]);
        rest = &rest[end..];
        rest = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
            .or_else(|| rest.strip_prefix('\r'))
            .unwrap_or(rest);
    }
    lines
}

/// Java `String.trim()`：去掉两端码点不大于 U+0020 的字符。
///
/// Java `String.trim()`: strips characters up to U+0020 from both ends.
fn java_trim(text: &str) -> &str {
    text.trim_matches(|character: char| character <= ' ')
}

fn check_length(line: &str) -> Result<(), String> {
    if line.len() > MAX_LINE_LENGTH && line.encode_utf16().count() > MAX_LINE_LENGTH {
        return Err(format!(
            "Command too long: {} characters",
            line.encode_utf16().count()
        ));
    }
    Ok(())
}

/// 官方 `CommandFunction.fromLines` 里不涉及命令树的部分。出错时整个函数作废，错误
/// 文本给日志用。
///
/// The part of official `CommandFunction.fromLines` that does not involve the command
/// tree. Any error voids the whole function; the text is for the log.
pub fn read_lines(text: &str) -> Result<Vec<Line>, String> {
    let raw = split_lines(text);
    let mut out = Vec::new();
    let mut index = 0;
    while index < raw.len() {
        let number = index + 1;
        let mut line = java_trim(raw[index]).to_owned();
        while line.ends_with('\\') {
            index += 1;
            if index == raw.len() {
                return Err("Line continuation at end of file".to_owned());
            }
            line.pop();
            line.push_str(java_trim(raw[index]));
            check_length(&line)?;
        }
        index += 1;
        check_length(&line)?;
        if let Some(kind) = classify(&line, number)? {
            out.push(Line { number, kind });
        }
    }
    Ok(out)
}

fn classify(line: &str, number: usize) -> Result<Option<LineKind>, String> {
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    if let Some(rest) = line.strip_prefix('/') {
        if rest.starts_with('/') {
            return Err(format!(
                "Unknown or invalid command '{line}' on line {number} (if you intended to make a comment, use '#' not '//')"
            ));
        }
        let name: String = rest
            .chars()
            .take_while(|&character| unquoted(character))
            .collect();
        return Err(format!(
            "Unknown or invalid command '{line}' on line {number} (did you mean '{name}'? Do not use a preceding forwards slash.)"
        ));
    }
    if let Some(body) = line.strip_prefix('$') {
        let template = Template::parse(body)
            .map_err(|error| format!("Can't parse function line {number}: '{body}': {error}"))?;
        return Ok(Some(LineKind::Macro(template)));
    }
    Ok(Some(LineKind::Command(line.to_owned())))
}

/// Brigadier `StringReader.isAllowedInUnquotedString`。
fn unquoted(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | '+')
}

/// 官方 `StringTemplate`：`segments[i]` 后面接第 `i` 个变量的值；段数可以比变量数多一。
///
/// Official `StringTemplate`: `segments[i]` is followed by the value of variable `i`;
/// there may be one more segment than variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub segments: Vec<String>,
    pub variables: Vec<String>,
}

impl Template {
    /// 官方 `StringTemplate.fromString`。
    ///
    /// Official `StringTemplate.fromString`.
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut segments = Vec::new();
        let mut variables = Vec::new();
        let mut start = 0;
        let mut index = input.find('$');
        while let Some(dollar) = index {
            if !input[dollar + 1..].starts_with('(') {
                index = find_from(input, '$', dollar + 1);
                continue;
            }
            segments.push(input[start..dollar].to_owned());
            let end = find_from(input, ')', dollar + 1).ok_or("Unterminated macro variable")?;
            let variable = &input[dollar + 2..end];
            if !valid_variable(variable) {
                return Err(format!("Invalid macro variable name '{variable}'"));
            }
            variables.push(variable.to_owned());
            start = end + 1;
            index = find_from(input, '$', start);
        }
        if start == 0 {
            return Err("No variables in macro".to_owned());
        }
        if start != input.len() {
            segments.push(input[start..].to_owned());
        }
        Ok(Self {
            segments,
            variables,
        })
    }

    /// 官方 `StringTemplate.substitute`：`arguments` 和 `variables` 一一对应。
    ///
    /// Official `StringTemplate.substitute`: `arguments` pairs up with `variables`.
    pub fn substitute(&self, arguments: &[&str]) -> Result<String, String> {
        let mut out = String::new();
        for (segment, argument) in self.segments.iter().zip(arguments) {
            out.push_str(segment);
            out.push_str(argument);
            check_length(&out)?;
        }
        if self.segments.len() > self.variables.len()
            && let Some(last) = self.segments.last()
        {
            out.push_str(last);
        }
        check_length(&out)?;
        Ok(out)
    }
}

fn find_from(text: &str, wanted: char, from: usize) -> Option<usize> {
    text.get(from..)?.find(wanted).map(|offset| from + offset)
}

/// 官方 `StringTemplate.isValidVariableName`：字母、数字或下划线（可以是空串）。
///
/// Official `StringTemplate.isValidVariableName`: letters, digits or underscores (the
/// empty string passes).
fn valid_variable(name: &str) -> bool {
    name.chars()
        .all(|character| character.is_alphanumeric() || character == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(text: &str) -> Vec<(usize, String)> {
        read_lines(text)
            .expect("函数有效")
            .into_iter()
            .map(|line| match line.kind {
                LineKind::Command(text) => (line.number, text),
                LineKind::Macro(template) => (line.number, format!("${:?}", template.variables)),
            })
            .collect()
    }

    #[test]
    fn comments_blank_lines_and_every_line_ending_are_handled() {
        let text = "# comment\r\n  say a  \n\n\tsay b\rsay c";
        assert_eq!(
            commands(text),
            [
                (2, "say a".to_owned()),
                (4, "say b".to_owned()),
                (5, "say c".to_owned())
            ]
        );
    }

    #[test]
    fn continuations_join_trimmed_lines_and_keep_the_first_number() {
        let text = "say a \\\n   b\\\n c\nsay d";
        assert_eq!(
            commands(text),
            [(1, "say a bc".to_owned()), (4, "say d".to_owned())]
        );
        assert_eq!(
            read_lines("say a\\"),
            Err("Line continuation at end of file".to_owned())
        );
        // 接出来的行以 `#` 开头就是注释。
        // A joined line that starts with `#` is a comment.
        assert!(commands("\\\n# joined").is_empty());
    }

    #[test]
    fn a_leading_slash_voids_the_function() {
        let error = read_lines("say ok\n/say hi").expect_err("斜杠开头是错误");
        assert!(error.contains("on line 2") && error.contains("did you mean 'say'"));
        assert!(
            read_lines("// note")
                .expect_err("双斜杠是错误")
                .contains("use '#' not '//'")
        );
    }

    #[test]
    fn templates_follow_the_official_scanner() {
        let template = Template::parse("say $(a) and $(b_2)!").expect("模板有效");
        assert_eq!(template.segments, ["say ", " and ", "!"]);
        assert_eq!(template.variables, ["a", "b_2"]);
        assert_eq!(
            template.substitute(&["1", "two"]).as_deref(),
            Ok("say 1 and two!")
        );
        // 不跟括号的 `$` 是普通字符；模板以变量结尾时没有多出来的段。
        // A `$` without a parenthesis is literal; a template ending in a variable has no
        // extra segment.
        let tail = Template::parse("give $5 to $(who)").expect("模板有效");
        assert_eq!(tail.segments, ["give $5 to "]);
        assert_eq!(tail.substitute(&["me"]).as_deref(), Ok("give $5 to me"));
        assert_eq!(
            Template::parse("say hi"),
            Err("No variables in macro".to_owned())
        );
        assert_eq!(
            Template::parse("say $(a"),
            Err("Unterminated macro variable".to_owned())
        );
        assert!(Template::parse("say $(a-b)").is_err());
        assert!(Template::parse("say $()").is_ok());
    }

    #[test]
    fn macro_lines_are_recognised_after_joining() {
        let lines = read_lines("$say \\\n$(x)\nsay y").expect("函数有效");
        assert!(matches!(&lines[0].kind, LineKind::Macro(template) if template.variables == ["x"]));
        assert_eq!(lines[1].kind, LineKind::Command("say y".to_owned()));
        assert!(read_lines("$say no variables").is_err());
    }
}
