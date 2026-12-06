import java.io.IOException;
import java.lang.classfile.ClassFile;
import java.lang.classfile.ClassModel;
import java.lang.classfile.CodeElement;
import java.lang.classfile.CodeModel;
import java.lang.classfile.Instruction;
import java.lang.classfile.Label;
import java.lang.classfile.MethodModel;
import java.lang.classfile.Opcode;
import java.lang.classfile.instruction.BranchInstruction;
import java.lang.classfile.instruction.ConstantInstruction;
import java.lang.classfile.instruction.FieldInstruction;
import java.lang.classfile.instruction.InvokeDynamicInstruction;
import java.lang.classfile.instruction.InvokeInstruction;
import java.lang.classfile.instruction.LabelTarget;
import java.lang.classfile.instruction.LineNumber;
import java.lang.classfile.instruction.LoadInstruction;
import java.lang.classfile.instruction.LocalVariable;
import java.lang.classfile.instruction.NewObjectInstruction;
import java.lang.classfile.instruction.StoreInstruction;
import java.lang.classfile.instruction.TypeCheckInstruction;
import java.lang.constant.MethodTypeDesc;
import java.nio.file.Path;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.Deque;
import java.util.Enumeration;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.jar.JarEntry;
import java.util.jar.JarFile;

/**
 * 扫描官方 26.3 服务端 jar 中全部游戏事件（GameEvent）发出点与 GameEvent 常量引用。
 * Scans the official 26.3 server jar for all GameEvent emission call sites and GameEvent field references.
 *
 * 用法 / Usage:
 *   java tools/audit-game-events.java [path/to/server-26.3.jar] [--tsv]
 */
public final class AuditGameEvents {
    private static final String GAME_EVENT_CLASS = "net/minecraft/world/level/gameevent/GameEvent";
    private static final String GAME_EVENT_CONTEXT = "net/minecraft/world/level/gameevent/GameEvent$Context";
    private static final String GAME_EVENT_DISPATCHER = "net/minecraft/world/level/gameevent/GameEventDispatcher";

    record CallSite(
            String className,
            String methodName,
            String methodDesc,
            int line,
            String targetOwner,
            String targetDesc,
            String eventExpr,
            String sourceExpr,
            String posExpr,
            String affectedStateExpr) {}

    record FieldRef(
            String className,
            String methodName,
            int line,
            String fieldName) {}

    record ContextExpr(String source, String affectedState) {}

    public static void main(String[] args) throws IOException {
        String jarPath = "target/vanilla/versions/26.3/server-26.3.jar";
        boolean tsv = false;
        for (String arg : args) {
            if (arg.equals("--tsv")) {
                tsv = true;
            } else {
                jarPath = arg;
            }
        }

        List<String> gameEventDeclarations = new ArrayList<>();
        List<CallSite> callSites = new ArrayList<>();
        List<FieldRef> indirectFieldRefs = new ArrayList<>();
        Set<String> allGameEventFields = new LinkedHashSet<>();

        ClassFile cf = ClassFile.of();
        try (JarFile jar = new JarFile(Path.of(jarPath).toFile())) {
            List<JarEntry> entries = new ArrayList<>();
            Enumeration<JarEntry> en = jar.entries();
            while (en.hasMoreElements()) {
                JarEntry e = en.nextElement();
                if (!e.isDirectory() && e.getName().endsWith(".class") && e.getName().startsWith("net/minecraft/")) {
                    entries.add(e);
                }
            }
            entries.sort(Comparator.comparing(JarEntry::getName));

            for (JarEntry entry : entries) {
                byte[] bytes = jar.getInputStream(entry).readAllBytes();
                ClassModel model = cf.parse(bytes);
                String className = model.thisClass().asInternalName();

                if (className.equals(GAME_EVENT_CLASS)) {
                    model.fields().forEach(f -> {
                        if (f.fieldTypeSymbol().descriptorString().contains("Holder")) {
                            allGameEventFields.add(f.fieldName().stringValue());
                        }
                    });
                }

                for (MethodModel method : model.methods()) {
                    String mName = method.methodName().stringValue();
                    String mDesc = method.methodType().stringValue();
                    if (mName.equals("gameEvent")) {
                        gameEventDeclarations.add(className + "." + mName + mDesc);
                    }
                    method.code().ifPresent(code ->
                            analyzeMethod(className, mName, mDesc, code, callSites, indirectFieldRefs));
                }
            }
        }

        callSites.sort(Comparator.comparing(CallSite::className)
                .thenComparing(CallSite::line)
                .thenComparing(CallSite::methodName));
        indirectFieldRefs.sort(Comparator.comparing(FieldRef::className)
                .thenComparing(FieldRef::line)
                .thenComparing(FieldRef::fieldName));

        if (tsv) {
            System.out.println("class\tmethod\tline\toverload\tevent\tsource\tposition\taffectedState");
            for (CallSite cs : callSites) {
                System.out.printf("%s\t%s\t%d\t%s%s\t%s\t%s\t%s\t%s%n",
                        shortClass(cs.className), cs.methodName, cs.line,
                        shortClass(cs.targetOwner), shortSig(cs.targetDesc),
                        clean(cs.eventExpr), clean(cs.sourceExpr), clean(cs.posExpr), clean(cs.affectedStateExpr));
            }
            return;
        }

        System.out.println("# Vanilla 26.3 GameEvent Emission Audit");
        System.out.println();
        System.out.println("- Jar: `" + jarPath + "`");
        System.out.println("- `GameEvent` registry fields: " + allGameEventFields.size());
        System.out.println("- `gameEvent` method declarations: " + gameEventDeclarations.size());
        System.out.println("- Direct `gameEvent(...)` call sites: " + callSites.size());
        System.out.println();

        System.out.println("## Method declarations named `gameEvent`");
        for (String decl : gameEventDeclarations) {
            System.out.println("- `" + decl + "`");
        }
        System.out.println();

        System.out.println("## Direct `gameEvent(...)` call sites (" + callSites.size() + ")");
        System.out.println("| # | Class | Method | Line | Overload | Event | Source | Position | AffectedState |");
        System.out.println("|---:|---|---|---:|---|---|---|---|---|");
        int idx = 1;
        for (CallSite cs : callSites) {
            System.out.printf("| %d | `%s` | `%s` | %d | `%s` | `%s` | `%s` | `%s` | `%s` |%n",
                    idx++,
                    shortClass(cs.className),
                    cs.methodName,
                    cs.line,
                    shortClass(cs.targetOwner) + shortSig(cs.targetDesc),
                    md(cs.eventExpr),
                    md(cs.sourceExpr),
                    md(cs.posExpr),
                    md(cs.affectedStateExpr));
        }
        System.out.println();

        System.out.println("## Indirect `GameEvent.*` field references in methods without direct `gameEvent(...)` call (" + indirectFieldRefs.size() + ")");
        System.out.println("| Class | Method | Line | GameEvent Field |");
        System.out.println("|---|---|---:|---|");
        for (FieldRef fr : indirectFieldRefs) {
            System.out.printf("| `%s` | `%s` | %d | `%s` |%n",
                    shortClass(fr.className), fr.methodName, fr.line, fr.fieldName);
        }
    }

    private static void analyzeMethod(
            String className,
            String methodName,
            String methodDesc,
            CodeModel code,
            List<CallSite> callSites,
            List<FieldRef> indirectFieldRefs) {

        boolean hasDirectCall = false;
        List<FieldRef> methodFieldRefs = new ArrayList<>();
        int scanLine = -1;
        for (CodeElement el : code) {
            if (el instanceof LineNumber ln) {
                scanLine = ln.line();
            } else if (el instanceof InvokeInstruction inv) {
                String name = inv.name().stringValue();
                String owner = inv.owner().asInternalName();
                if (name.equals("gameEvent") || (owner.equals(GAME_EVENT_DISPATCHER) && name.equals("post"))) {
                    hasDirectCall = true;
                }
            } else if (el instanceof FieldInstruction fi) {
                if (fi.owner().asInternalName().equals(GAME_EVENT_CLASS)
                        && fi.opcode() == Opcode.GETSTATIC
                        && fi.typeSymbol().descriptorString().contains("Holder")) {
                    methodFieldRefs.add(new FieldRef(className, methodName, scanLine, fi.name().stringValue()));
                }
            }
        }

        if (!hasDirectCall) {
            if (!className.equals(GAME_EVENT_CLASS)
                    && !className.startsWith("net/minecraft/world/level/gameevent/vibrations/")
                    && !className.startsWith("net/minecraft/data/")) {
                indirectFieldRefs.addAll(methodFieldRefs);
            }
            return;
        }

        // 收集局部变名表（按指令区间）/ Collect local variable names with live instruction ranges.
        List<CodeElement> elements = code.elementList();
        Map<Label, Integer> labelIndex = new HashMap<>();
        for (int i = 0; i < elements.size(); i++) {
            if (elements.get(i) instanceof LabelTarget lt) {
                labelIndex.put(lt.label(), i);
            }
        }
        record LocalRange(int slot, int start, int end, String name) {}
        List<LocalRange> localRanges = new ArrayList<>();
        for (CodeElement el : elements) {
            if (el instanceof LocalVariable lv) {
                int s = labelIndex.getOrDefault(lv.startScope(), 0);
                int e = labelIndex.getOrDefault(lv.endScope(), elements.size());
                localRanges.add(new LocalRange(lv.slot(), s, e, lv.name().stringValue()));
            }
        }
        Map<Integer, String> fallbackLocals = new HashMap<>();
        for (LocalRange r : localRanges) {
            fallbackLocals.putIfAbsent(r.slot(), r.name());
        }

        Map<Label, List<String>> mergedStacks = new HashMap<>();
        Map<Integer, String> storedLocals = new HashMap<>();
        Deque<String> stack = new ArrayDeque<>();
        int currentLine = -1;

        for (int i = 0; i < elements.size(); i++) {
            CodeElement el = elements.get(i);
            if (el instanceof LineNumber ln) {
                currentLine = ln.line();
                continue;
            }
            if (el instanceof LabelTarget lt) {
                List<String> incoming = mergedStacks.get(lt.label());
                if (incoming != null) {
                    if (stack.isEmpty()) {
                        for (int j = incoming.size() - 1; j >= 0; j--) {
                            stack.push(incoming.get(j));
                        }
                    } else if (stack.size() == incoming.size()) {
                        List<String> cur = new ArrayList<>(stack);
                        stack.clear();
                        for (int j = cur.size() - 1; j >= 0; j--) {
                            stack.push(mergeExpr(cur.get(j), incoming.get(j)));
                        }
                    }
                }
                continue;
            }
            if (!(el instanceof Instruction inst)) {
                continue;
            }

            Opcode op = inst.opcode();
            switch (inst) {
                case LoadInstruction li -> {
                    int slot = li.slot();
                    String name = null;
                    for (LocalRange r : localRanges) {
                        if (r.slot() == slot && i >= r.start() && i <= r.end()) {
                            name = r.name();
                            break;
                        }
                    }
                    if (name == null) {
                        name = fallbackLocals.getOrDefault(slot, "local" + slot);
                    }
                    String stored = storedLocals.get(slot);
                    if (stored != null && (stored.contains("GameEvent.") || stored.startsWith("Context("))) {
                        stack.push(stored);
                    } else {
                        stack.push(name);
                    }
                }
                case StoreInstruction si -> {
                    String val = pop(stack);
                    storedLocals.put(si.slot(), val);
                }
                case ConstantInstruction ci -> {
                    if (op == Opcode.ACONST_NULL) {
                        stack.push("null");
                    } else {
                        Object val = ci.constantValue();
                        stack.push(val == null ? "null" : String.valueOf(val));
                    }
                }
                case FieldInstruction fi -> {
                    String owner = shortClass(fi.owner().asInternalName());
                    String name = fi.name().stringValue();
                    switch (op) {
                        case GETSTATIC -> stack.push(owner + "." + name);
                        case PUTSTATIC -> pop(stack);
                        case GETFIELD -> {
                            String recv = pop(stack);
                            stack.push(recv + "." + name);
                        }
                        case PUTFIELD -> {
                            pop(stack);
                            pop(stack);
                        }
                        default -> {}
                    }
                }
                case NewObjectInstruction noi -> {
                    stack.push("new " + shortClass(noi.className().asInternalName()));
                }
                case TypeCheckInstruction tci -> {
                    if (op == Opcode.INSTANCEOF) {
                        String v = pop(stack);
                        stack.push(v + " instanceof " + shortClass(tci.type().asInternalName()));
                    }
                }
                case BranchInstruction bi -> {
                    int pops = switch (op) {
                        case GOTO, GOTO_W -> 0;
                        case IF_ICMPEQ, IF_ICMPNE, IF_ICMPLT, IF_ICMPGE, IF_ICMPGT, IF_ICMPLE, IF_ACMPEQ, IF_ACMPNE -> 2;
                        default -> 1;
                    };
                    for (int p = 0; p < pops; p++) pop(stack);
                    List<String> snap = new ArrayList<>(stack);
                    mergedStacks.merge(bi.target(), snap, AuditGameEvents::mergeStackLists);
                    if (op == Opcode.GOTO || op == Opcode.GOTO_W) {
                        stack.clear();
                    }
                }
                case InvokeDynamicInstruction idi -> {
                    MethodTypeDesc mtd = idi.typeSymbol();
                    for (int p = 0; p < mtd.parameterCount(); p++) pop(stack);
                    if (!mtd.returnType().descriptorString().equals("V")) {
                        stack.push("lambda:" + idi.name().stringValue());
                    }
                }
                case InvokeInstruction inv -> {
                    MethodTypeDesc mtd = inv.typeSymbol();
                    int paramCount = mtd.parameterCount();
                    List<String> argVals = new ArrayList<>(paramCount);
                    for (int p = 0; p < paramCount; p++) argVals.add(pop(stack));
                    java.util.Collections.reverse(argVals);
                    String recv = (op == Opcode.INVOKESTATIC) ? null : pop(stack);

                    String owner = inv.owner().asInternalName();
                    String name = inv.name().stringValue();
                    String desc = inv.type().stringValue();

                    if (name.equals("gameEvent") || (owner.equals(GAME_EVENT_DISPATCHER) && name.equals("post"))) {
                        CallSite cs = decodeCallSite(className, methodName, methodDesc, currentLine, owner, desc, recv, argVals);
                        if (cs != null) {
                            callSites.add(cs);
                        }
                    }

                    // 构造返回表达式 / Build return value expression.
                    if (owner.equals(GAME_EVENT_CONTEXT) && name.equals("of")) {
                        if (paramCount == 1) {
                            String p0 = mtd.parameterType(0).descriptorString();
                            if (p0.contains("BlockState")) {
                                stack.push("Context(null, " + argVals.get(0) + ")");
                            } else {
                                stack.push("Context(" + argVals.get(0) + ", null)");
                            }
                        } else if (paramCount == 2) {
                            stack.push("Context(" + argVals.get(0) + ", " + argVals.get(1) + ")");
                        }
                    } else if (owner.equals(GAME_EVENT_CONTEXT) && name.equals("<init>")) {
                        // new Context(entity, state) after DUP: replace top of stack
                        if (!stack.isEmpty() && stack.peek().startsWith("new GameEvent$Context")) {
                            stack.pop();
                            stack.push("Context(" + argVals.get(0) + ", " + argVals.get(1) + ")");
                        }
                    } else if (name.equals("<init>")) {
                        // keep duplicated receiver on stack
                    } else if (!mtd.returnType().descriptorString().equals("V")) {
                        if (owner.equals("net/minecraft/world/phys/Vec3") && name.equals("atCenterOf")) {
                            stack.push("center(" + argVals.get(0) + ")");
                        } else if (owner.equals("net/minecraft/world/phys/Vec3") && name.equals("atBottomCenterOf")) {
                            stack.push("bottomCenter(" + argVals.get(0) + ")");
                        } else if (recv != null) {
                            stack.push(recv + "." + name + "(" + String.join(", ", argVals) + ")");
                        } else {
                            stack.push(shortClass(owner) + "." + name + "(" + String.join(", ", argVals) + ")");
                        }
                    }
                }
                default -> {
                    // 简单栈操作 / Basic stack ops
                    switch (op) {
                        case POP, POP2 -> pop(stack);
                        case DUP -> {
                            String top = stack.peek();
                            if (top != null) stack.push(top);
                        }
                        case SWAP -> {
                            if (stack.size() >= 2) {
                                String a = stack.pop();
                                String b = stack.pop();
                                stack.push(a);
                                stack.push(b);
                            }
                        }
                        case RETURN, ARETURN, IRETURN, LRETURN, FRETURN, DRETURN, ATHROW -> stack.clear();
                        case AALOAD, IALOAD, LALOAD, FALOAD, DALOAD, BALOAD, CALOAD, SALOAD -> {
                            String idx = pop(stack);
                            String arr = pop(stack);
                            stack.push(arr + "[" + idx + "]");
                        }
                        case AASTORE, IASTORE, LASTORE, FASTORE, DASTORE, BASTORE, CASTORE, SASTORE -> {
                            pop(stack); pop(stack); pop(stack);
                        }
                        case IADD, LADD, FADD, DADD, ISUB, LSUB, FSUB, DSUB,
                             IMUL, LMUL, FMUL, DMUL, IDIV, LDIV, FDIV, DDIV,
                             IREM, LREM, FREM, DREM, IAND, IOR, IXOR, ISHL, ISHR, IUSHR,
                             LCMP, FCMPL, FCMPG, DCMPL, DCMPG -> {
                            String b = pop(stack);
                            String a = pop(stack);
                            stack.push("(" + a + " op " + b + ")");
                        }
                        case NEWARRAY, ANEWARRAY -> {
                            pop(stack);
                            stack.push("new[]");
                        }
                        case ARRAYLENGTH -> {
                            String a = pop(stack);
                            stack.push(a + ".length");
                        }
                        case I2L, I2F, I2D, L2I, L2F, L2D, F2I, F2L, F2D, D2I, D2L, D2F, I2B, I2C, I2S, INEG, LNEG, FNEG, DNEG -> {}
                        default -> {}
                    }
                }
            }
        }
    }

    private static CallSite decodeCallSite(
            String className, String methodName, String methodDesc, int line,
            String owner, String desc, String recv, List<String> args) {
        // 跳过接口默认重载、Entity.gameEvent 转发、ServerLevel 派发入口以及零参 record getter
        // Skip interface defaults, Entity.gameEvent forwarding, ServerLevel dispatcher entry, and 0-arg record getters
        if (desc.startsWith("()")) {
            return null;
        }
        if (className.equals("net/minecraft/world/level/LevelAccessor") && methodName.equals("gameEvent")) {
            return null;
        }
        if (className.equals("net/minecraft/world/entity/Entity") && methodName.equals("gameEvent")) {
            return null;
        }
        if (className.equals("net/minecraft/server/level/ServerLevel") && methodName.equals("gameEvent")
                && owner.equals(GAME_EVENT_DISPATCHER)) {
            return null;
        }

        if (owner.equals(GAME_EVENT_DISPATCHER)) {
            ContextExpr ctx = parseContext(args.get(2));
            return new CallSite(className, methodName, methodDesc, line, owner, desc,
                    args.get(0), ctx.source, args.get(1), ctx.affectedState);
        }

        // Entity.gameEvent(Holder)
        if (args.size() == 1) {
            return new CallSite(className, methodName, methodDesc, line, owner, desc,
                    args.get(0), recv, recv + ".position()", "null");
        }
        // Entity.gameEvent(Holder, Entity)
        if (args.size() == 2) {
            return new CallSite(className, methodName, methodDesc, line, owner, desc,
                    args.get(0), args.get(1), recv + ".position()", "null");
        }
        // LevelAccessor / Level / ServerLevel 3-arg overloads
        if (args.size() == 3) {
            if (desc.startsWith("(Lnet/minecraft/world/entity/Entity;")) {
                // gameEvent(Entity source, Holder<GameEvent>, BlockPos|Vec3)
                String pos = desc.contains("BlockPos") ? "center(" + args.get(2) + ")" : args.get(2);
                return new CallSite(className, methodName, methodDesc, line, owner, desc,
                        args.get(1), args.get(0), pos, "null");
            } else {
                // gameEvent(Holder|ResourceKey, BlockPos|Vec3, Context)
                String pos = desc.contains("BlockPos") ? "center(" + args.get(1) + ")" : args.get(1);
                ContextExpr ctx = parseContext(args.get(2));
                return new CallSite(className, methodName, methodDesc, line, owner, desc,
                        args.get(0), ctx.source, pos, ctx.affectedState);
            }
        }
        return new CallSite(className, methodName, methodDesc, line, owner, desc,
                String.join(", ", args), "?", "?", "?");
    }

    private static ContextExpr parseContext(String expr) {
        if (expr.startsWith("Context(") && expr.endsWith(")")) {
            String inner = expr.substring(8, expr.length() - 1);
            int depth = 0;
            for (int i = 0; i < inner.length(); i++) {
                char c = inner.charAt(i);
                if (c == '(') depth++;
                else if (c == ')') depth--;
                else if (c == ',' && depth == 0) {
                    return new ContextExpr(inner.substring(0, i).trim(), inner.substring(i + 1).trim());
                }
            }
        }
        return new ContextExpr("ctx:" + expr, "ctx:" + expr);
    }

    private static List<String> mergeStackLists(List<String> a, List<String> b) {
        if (a.size() != b.size()) return b;
        List<String> out = new ArrayList<>(a.size());
        for (int i = 0; i < a.size(); i++) {
            out.add(mergeExpr(a.get(i), b.get(i)));
        }
        return out;
    }

    private static String mergeExpr(String a, String b) {
        if (a.equals(b)) return a;
        if (a.contains(b)) return a;
        if (b.contains(a)) return b;
        return a + " | " + b;
    }

    private static String pop(Deque<String> stack) {
        return stack.isEmpty() ? "?" : stack.pop();
    }

    private static String shortClass(String internal) {
        int slash = internal.lastIndexOf('/');
        return slash >= 0 ? internal.substring(slash + 1) : internal;
    }

    private static String shortSig(String desc) {
        MethodTypeDesc mtd = MethodTypeDesc.ofDescriptor(desc);
        List<String> parts = new ArrayList<>();
        for (var p : mtd.parameterList()) {
            parts.add(p.displayName());
        }
        return "(" + String.join(", ", parts) + ")";
    }

    private static String clean(String s) {
        return s.replace('\t', ' ').replace('\n', ' ');
    }

    private static String md(String s) {
        return clean(s).replace("|", "\\|");
    }
}
