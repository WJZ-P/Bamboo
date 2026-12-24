/**
 * 界面的部件，每个都是方块世界里的东西。只认识主题和文字，不认识服务器；样子和每种状态都在样张页里
 * （`gallery.html`）。最外面放一个 `<Overlays />`，画任何东西之前调 `startTheme()` 和 `installTextures()`。
 *
 * The parts every page is built from, each one a thing from the game. They know the theme and the
 * language, never the server. See each of them in every state on `gallery.html`. Mount `<Overlays />`
 * once, and call `startTheme()` and `installTextures()` before the first render.
 */
// 按的
export { Button, IconButton, Link } from "./Button";
export type { ButtonProps, ButtonSize, ButtonTone, IconButtonProps, LinkProps } from "./Button";
export { HoldButton } from "./HoldButton";
export type { HoldButtonProps } from "./HoldButton";
// 填的、选的
export { Field, Input, NumberInput, rangeText, SearchInput, TextArea } from "./Field";
export type { FieldProps, InputProps, NumberInputProps, SearchInputProps, TextAreaProps } from "./Field";
export { Slide } from "./Slide";
export type { SlideProps } from "./Slide";
export { Choices, Lever, PickList, Tick } from "./Choice";
export type { Choice, ChoicesProps, LeverProps, PickListProps, TickProps } from "./Choice";
export { Pick } from "./Pick";
export type { PickOption, PickProps } from "./Pick";
// 窗口和摆放
export { Block, Dim, Grow, Line, Split, Stack, Window } from "./Window";
export type { BlockProps, SplitProps, WindowProps } from "./Window";
export { TabPanel, Tabs } from "./Tabs";
export type { TabItem, TabPanelProps, TabsProps } from "./Tabs";
export { Empty, Facts, Fold, Notice, Skeleton, Tag, Unseen } from "./Display";
export type { EmptyProps, FactsProps, FoldProps, NoticeProps, SkeletonProps, TagProps } from "./Display";
export { Rows } from "./Rows";
export type { Column, RowAction, RowsHandle, RowsProps, Sort } from "./Rows";
// 游戏里的东西
export { Slot, Slots } from "./Slots";
export type { SlotProps, SlotsProps } from "./Slots";
export { BossBar, Count, Food, Hearts, Ping, XpBar } from "./Bars";
export type { BossBarProps, CountProps, FoodProps, HeartsProps, XpBarProps } from "./Bars";
export { Head, Icon } from "./Icon";
export type { HeadProps, IconName } from "./Icon";
export { Doll } from "./Doll";
export type { DollProps } from "./Doll";
export { Book, Sign } from "./Sign";
export type { BookProps, SignProps } from "./Sign";
export { Chart } from "./Chart";
export type { ChartLane, ChartProps, ChartSpan } from "./Chart";
export { Ticks } from "./Ticks";
export type { TicksProps } from "./Ticks";
// 浮在上面的
export { Overlays } from "./Overlays";
export { ask, ConfirmDialog, Dialog } from "./Dialog";
export type { ConfirmProps, DialogProps, Question } from "./Dialog";
export { MenuButton, Popover, PopoverButton } from "./Popover";
export type { MenuButtonProps, MenuItem, PopoverButtonProps, PopoverProps } from "./Popover";
export { hideTip, tip } from "./Tip";
export type { TipBody, TipLines } from "./Tip";
export { toast } from "./toast";
export type { ToastAction, ToastWords } from "./toast";
// 手感、时间、零碎
export { burst, burstFrom, clickSound, lively, pressed, setMotion, setSound, spring, useMotion, useSound } from "./effects";
export type { Dust } from "./effects";
export { Ago, Clock, Since, useNow, When } from "./Time";
export { copyText, writeClipboard } from "./copy";
export { bob, chestFace, cut, media, nudge, onDark, onLight, scroll, tiled, unseen, wellFace, windowFace } from "./styles";
