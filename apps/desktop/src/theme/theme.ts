/**
 * 全局设计变量。
 *
 * 一个美术像素等于 2 个 CSS 像素（`unit`）：描边、斜面、间距都取 2 的倍数，材质瓦片和
 * 图标按 2 倍或 3 倍整数放大。颜色都是自己挑的色值：墨色打底，石头灰做普通控件，
 * 竹子绿是主色，红石红表示危险，金色给焦点和提醒，钻石青给内存曲线。
 *
 * Global design tokens. One art pixel is 2 CSS pixels; borders, bevels and spacing are
 * multiples of 2 and tiles and icons scale by whole numbers.
 */
export const theme = {
  light: false,
  unit: 2,
  color: {
    ink: "#000000",
    /** 窗口最底下的颜色，背景世界还没画出来时露出的就是它。 */
    void: "#07080d",

    text: "#f6f6f2",
    textDim: "#b9bcc8",
    textFaint: "#a2a8b9",
    /** 文字的硬投影，取文字亮度的四分之一。 */
    textShadow: "#1c1c22",

    /** 「屏幕」面：压在世界上的深色半透明面板。 */
    screen: "rgba(16, 19, 26, 0.91)",
    screenSolid: "#12131b",
    screenLight: "rgba(255, 255, 255, 0.11)",
    screenShade: "rgba(0, 0, 0, 0.5)",
    /** 面板里再往下凹一层的区域：日志、数据格、输入框。 */
    well: "rgba(0, 0, 0, 0.46)",
    wellSolid: "#08090d",
    rule: "rgba(255, 255, 255, 0.13)",
    hover: "rgba(255, 255, 255, 0.07)",
    /** 按钮、输入框、滑块悬停和拖动时的描边。 */
    edge: "#ffffff",

    /** 「容器」面：浅灰的箱子面板，只给弹窗这类要抓住视线的东西用。 */
    container: "#c6c6c6",
    containerLight: "#ffffff",
    containerShade: "#555555",
    containerText: "#2c2c30",
    containerTextDim: "#48484f",
    slot: "#8b8b8b",
    slotShade: "#373737",

    field: "#000000",
    fieldBorder: "#a0a0a0",

    stone: { face: "#6f6f6f", light: "#a9a9a9", dark: "#3d3d3d", text: "#ffffff" },
    bamboo: { face: "#3f8f27", light: "#84d455", dark: "#1d4f12", text: "#ffffff" },
    redstone: { face: "#b3271d", light: "#f0695b", dark: "#5a100b", text: "#ffffff" },

    green: "#7fe04f",
    greenDeep: "#3f8f27",
    red: "#ff5a4a",
    gold: "#ffd83d",
    goldDeep: "#c8901c",
    diamond: "#5fe3e8",
    violet: "#b48cff",
    offline: "#8a8d9c",
  },
  chart: {
    grid: "rgba(255, 255, 255, 0.08)",
    cpu: "#7fe04f",
    cpuFill: "rgba(127, 224, 79, 0.30)",
    system: "#ffd83d",
    memory: "#5fe3e8",
    memoryFill: "rgba(95, 227, 232, 0.28)",
  },
  /** 日志级别的颜色，取聊天栏十六色里的五个。 */
  log: {
    ERROR: "#ff5555",
    WARN: "#ffaa00",
    INFO: "#55ff55",
    DEBUG: "#55ffff",
    TRACE: "#aaaaaa",
  },
  font: {
    family: `"Fusion Pixel", "Microsoft YaHei UI", "PingFang SC", monospace`,
    /**
     * 字体的原生点阵是 12px，整数倍最清晰；但 12px 在设置页这类大段文字里太小，用户要求放大，
     * 所以正文取 16px（边缘略软，换可读性）。标题和数字用 24 / 36 / 48 这些整数倍。
     * The font's native grid is 12px and integer multiples are sharpest, but 12px is too
     * small for long text, so body text is 16px; titles and numbers use whole multiples.
     */
    tiny: "12px",
    body: "16px",
    title: "24px",
    display: "36px",
    hero: "48px",
  },
  motion: {
    /** 位移类动画共用的缓动：出发快、收尾柔。 */
    ease: "cubic-bezier(0.2, 0.9, 0.3, 1)",
    /** 悬停、松手时略微过头再回来。 / A slight overshoot for hovering and letting go. */
    spring: "cubic-bezier(0.3, 1.5, 0.5, 1)",
    easeIn: "cubic-bezier(0.4, 0, 1, 1)",
    press: 120,
    quick: 160,
    enter: 220,
    exit: 100,
    slow: 300,
    stagger: 32,
  },
  layout: {
    gap: 12,
    inset: 16,
    row: 24,
    header: 36,
    titleBar: 40,
    hotbar: 92,
  },
};

export type ThemeType = typeof theme;

export const lightTheme: ThemeType = {
  ...theme,
  light: true,
  color: {
    ...theme.color,
    ink: "#42463a",
    void: "#e0e6d8",
    text: "#232720",
    textDim: "#374437",
    textFaint: "#485747",
    textShadow: "transparent",
    screen: "rgba(243,245,230,.96)",
    screenSolid: "#f5f6eb",
    screenLight: "#ffffff",
    screenShade: "#9ea78e",
    well: "rgba(216,225,204,.9)",
    wellSolid: "#e4ebda",
    rule: "rgba(45,65,31,.23)",
    hover: "rgba(65,106,42,.15)",
    edge: "#276919",
    field: "#ffffff",
    fieldBorder: "#717965",
    green: "#276919",
    greenDeep: "#367823",
    red: "#aa251a",
    gold: "#855006",
    diamond: "#006677",
    violet: "#63368c",
    offline: "#596254",
  },
  chart: {
    grid: "#c0c9b9",
    cpu: "#306f1a",
    cpuFill: "#94c77c",
    system: "#9d5603",
    memory: "#046375",
    memoryFill: "#99cfd0",
  },
  log: { ERROR: "#ab251c", WARN: "#914a00", INFO: "#256421", DEBUG: "#006171", TRACE: "#525553" },
};
