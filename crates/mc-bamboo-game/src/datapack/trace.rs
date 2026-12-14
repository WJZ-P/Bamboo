//! `/debug function` 的追踪输出：官方 `DebugCommand.Tracer`。
//!
//! 追踪期间的输出先攒在内存里，上下文结束时（官方 `ExecutionContext.close` →
//! `Tracer.close`）交给后台线程写进服务器目录的 `debug/` 下，世界线程不碰磁盘。
//!
//! The output of `/debug function`: vanilla `DebugCommand.Tracer`. While tracing the output
//! accumulates in memory; when the context ends (vanilla `ExecutionContext.close` →
//! `Tracer.close`) a background thread writes it under the server directory's `debug/`, so
//! the world thread never touches the disk.

use std::{fmt::Write as _, path::PathBuf};

use mc_bamboo_protocol::text::Component;

/// 官方 `PrintWriter.println` 用的 `System.lineSeparator()`。
///
/// `System.lineSeparator()`, which vanilla `PrintWriter.println` uses.
const LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// 官方 `Tracer.INDENT_OFFSET` 和每级缩进的四个空格。
///
/// Vanilla `Tracer.INDENT_OFFSET` and the four spaces of each level.
const INDENT_OFFSET: i32 = 1;
const INDENT: &str = "    ";

/// 官方 `DebugCommand.Tracer`。
///
/// Vanilla `DebugCommand.Tracer`.
pub(crate) struct Tracer {
    /// 写到哪个文件。 / The file written at the end.
    path: PathBuf,
    out: String,
    last_indent: i32,
    waiting_for_result: bool,
}

impl Tracer {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            out: String::new(),
            last_indent: 0,
            waiting_for_result: false,
        }
    }

    fn print_indent(&mut self, indent: i32) {
        for _ in 0..indent + INDENT_OFFSET {
            self.out.push_str(INDENT);
        }
    }

    fn indent_and_save(&mut self, indent: i32) {
        self.print_indent(indent);
        self.last_indent = indent;
    }

    fn new_line(&mut self) {
        if self.waiting_for_result {
            self.out.push_str(LINE);
            self.waiting_for_result = false;
        }
    }

    /// `TraceCustomExecutor` 里那个 `CallFunction` 子类先打一行函数名。
    ///
    /// The `CallFunction` subclass inside `TraceCustomExecutor` prints the function id first.
    pub(crate) fn header(&mut self, id: &str) {
        self.out.push_str(id);
        self.out.push_str(LINE);
    }

    /// 官方 `onCommand`。 / Vanilla `onCommand`.
    pub(crate) fn on_command(&mut self, depth: u32, command: &str) {
        self.new_line();
        self.indent_and_save(depth as i32);
        self.out.push_str("[C] ");
        self.out.push_str(command);
        self.waiting_for_result = true;
    }

    /// 官方 `onReturn`。 / Vanilla `onReturn`.
    pub(crate) fn on_return(&mut self, depth: u32, command: &str, result: i32) {
        if self.waiting_for_result {
            let _ = write!(self.out, " -> {result}{LINE}");
            self.waiting_for_result = false;
        } else {
            self.indent_and_save(depth as i32);
            let _ = write!(self.out, "[R = {result}] {command}{LINE}");
        }
    }

    /// 官方 `onCall`。 / Vanilla `onCall`.
    pub(crate) fn on_call(&mut self, depth: u32, id: &str, size: usize) {
        self.new_line();
        self.indent_and_save(depth as i32);
        let _ = write!(self.out, "[F] {id} size={size}{LINE}");
    }

    /// 官方 `onError`：不换行。 / Vanilla `onError`: no line break.
    pub(crate) fn on_error(&mut self, message: &Component) {
        self.new_line();
        self.indent_and_save(self.last_indent + 1);
        self.out.push_str("[E] ");
        crate::command::rcon_text::append(message.tag(), &mut self.out);
    }

    /// 官方 `sendSystemMessage`：缩进不记下来。
    ///
    /// Vanilla `sendSystemMessage`: the indent is not saved.
    pub(crate) fn system_message(&mut self, message: &Component) {
        self.new_line();
        self.print_indent(self.last_indent + 1);
        self.out.push_str("[M] ");
        crate::command::rcon_text::append(message.tag(), &mut self.out);
        self.out.push_str(LINE);
    }

    /// 官方 `close`：在后台线程建目录、写文件；失败照官方记 `Tracing failed`。
    ///
    /// Vanilla `close`: create the directory and write the file on a background thread;
    /// a failure logs `Tracing failed` as vanilla does.
    pub(crate) fn close(self) {
        let Self { path, out, .. } = self;
        let job = move || {
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, out));
            if let Err(error) = written {
                tracing::warn!("Tracing failed: {error}");
            }
        };
        if let Err(error) = std::thread::Builder::new()
            .name("debug-trace".into())
            .spawn(job)
        {
            tracing::warn!("Tracing failed: {error}");
        }
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 照 `DebugCommand.Tracer` 的字节码手推的一段输出：`a:f` 里先设分数（带一条反馈），
    /// 再调 `a:g`（`a:g` 里一条命令没有反馈），最后一条命令失败。
    ///
    /// Output worked out by hand from the `DebugCommand.Tracer` bytecode: `a:f` sets a
    /// score (with one feedback line), calls `a:g` (one command without feedback), and its
    /// last command fails.
    #[test]
    fn the_trace_follows_the_vanilla_indentation_and_markers() {
        let mut tracer = Tracer::new(PathBuf::new());
        tracer.header("a:f");
        tracer.on_call(0, "a:f", 3);
        tracer.on_command(1, "scoreboard players set #v x 3");
        tracer.system_message(&Component::text("Set"));
        tracer.on_return(1, "scoreboard players set #v x 3", 3);
        tracer.on_command(1, "function a:g");
        tracer.system_message(&Component::text("Running"));
        tracer.on_call(1, "a:g", 1);
        tracer.on_command(2, "scoreboard players add #v x 1");
        tracer.on_return(2, "scoreboard players add #v x 1", 4);
        tracer.on_command(1, "scoreboard players get #nobody x");
        tracer.on_error(&Component::text("none"));
        tracer.system_message(&Component::text("none"));
        let expected = [
            "a:f",
            "    [F] a:f size=3",
            "        [C] scoreboard players set #v x 3",
            "            [M] Set",
            "        [R = 3] scoreboard players set #v x 3",
            "        [C] function a:g",
            "            [M] Running",
            "        [F] a:g size=1",
            "            [C] scoreboard players add #v x 1 -> 4",
            "        [C] scoreboard players get #nobody x",
            "            [E] none                [M] none",
            "",
        ]
        .join(LINE);
        assert_eq!(tracer.text(), expected);
    }
}
