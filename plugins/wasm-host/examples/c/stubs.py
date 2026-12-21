#!/usr/bin/env python3
"""契约里每个导出都要有定义。这个脚本读生成的 plugin.h，给全部导出写一份弱符号的缺省实现，
插件只写自己要的那几个。

Every export of the contract needs a definition. This script reads the generated plugin.h
and writes weak defaults for all exports, so a plugin defines only the ones it wants.
"""
import re
import sys

header, output = sys.argv[1], sys.argv[2]
prototype = re.compile(r"^(int32_t|void) (exports_plugin_\w+)\((.*)\);$")
# 插件必须自己提供的。 / The plugin must provide these itself.
required = {"exports_plugin_manifest", "exports_plugin_load"}
lines = ['#include "plugin.h"', ""]
for line in open(header, encoding="utf-8"):
    found = prototype.match(line.strip())
    if not found or found.group(2) in required:
        continue
    result, name, parameters = found.groups()
    if name == "exports_plugin_save_dev_state":
        # The default callback has no state. Initialize both fields of the out list.
        out = parameters.split("*")[-1].strip()
        body = f"{out}->ptr = 0; {out}->len = 0;"
    elif result == "void":
        body = ""
    elif "uint16_t flags" in parameters:
        # 没处理的事件保持原样。 / An unhandled event is left as it was.
        body = "return flags & 1;"
    else:
        body = "return 0;"
    lines.append(f"__attribute__((weak)) {result} {name}({parameters}) {{ {body} }}")
open(output, "w", encoding="utf-8").write("\n".join(lines) + "\n")
