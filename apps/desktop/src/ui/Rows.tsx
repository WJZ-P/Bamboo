import {
  type CSSProperties,
  type KeyboardEvent,
  memo,
  type ReactNode,
  type Ref,
  useCallback,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import styled from "styled-components";

import { t } from "../i18n";
import { usePhone } from "../theme";
import { cut, media, scroll } from "./styles";

/**
 * 一张表，行一样高，只画看得见的那几行，上千人也一样快。
 *
 * - 整张表只占一个 Tab 位置：上下键走行，回车打开，右键走到行尾的动作，再往上走到标题能排序。
 * - 手机上一行变两行：主要的在上面，`under` 的几列合成底下小一号的一句。
 *
 * A table of equal rows that renders only what is in view. It is a single Tab stop: arrows walk the
 * rows, Enter opens one, Right reaches the row's action, and the header sorts from the keyboard too.
 */
export interface Column<T> {
  id: string;
  title: ReactNode;
  cell: (item: T) => ReactNode;
  /** 占多宽，写法同栅格：`2fr`、`96px`。缺省 `1fr`。 */
  width?: string;
  align?: "end";
  /** 点标题能按它排。 */
  sortable?: boolean;
  /** 手机上放哪：第一行、第二行、靠右、不画。缺省第一列在第一行，别的不画。 */
  phone?: "main" | "under" | "end" | "none";
}

export interface Sort {
  by: string;
  /** 从大到小。 */
  down: boolean;
}

export interface RowAction {
  label: string;
  /** 读屏念的，带上是哪一行：「解封 Steve」。 */
  name: string;
  run: () => void;
}

export interface RowsHandle {
  /** 把焦点放到表上，从详情回来时用。 */
  focus: () => void;
}

export interface RowsProps<T> {
  /** 读屏念的名字：「在线的人」。 */
  label: string;
  items: readonly T[];
  /** 认得出是哪一行。 */
  id: (item: T) => string;
  /** 放在模块顶层，或者用 `useMemo`，行才不会跟着白画。 / Keep stable, or every row re-renders. */
  columns: readonly Column<T>[];
  /** 最前面的头像，手机上跨两行。 */
  lead?: (item: T) => ReactNode;
  /** 行尾的一个动作：解封、移出。 */
  action?: (item: T) => RowAction | null;
  /** 正在看的那一行。 */
  selected?: string | null;
  /** 点一行，或者在行上按回车。 */
  onOpen?: (item: T) => void;
  /** 上下键走到哪行就打开哪行，旁边有详情时用。 */
  follow?: boolean;
  sort?: Sort;
  onSort?: (sort: Sort) => void;
  /** 一行多高，缺省 44；手机上有第二行时 60。 */
  rowHeight?: number;
  /** 一行都没有时放什么。 */
  empty?: ReactNode;
  /** 滚到快到底了，去取下一页。 */
  onEnd?: () => void;
  /** 不自己滚，有几行就多高，跟着外面滚。行不多的表用。 */
  flow?: boolean;
  ref?: Ref<RowsHandle>;
  className?: string;
}

const HEAD = 36;
/** 上下各多画几行，滚得快也不露白。 */
const SPARE = 8;

const Table = styled.div`
  position: relative;
  flex: 1;
  min-width: 0;
  min-height: 0;

  &:not([data-flow]) {
    ${scroll}
  }

  &[data-flow] {
    flex: none;
  }

  &:focus-visible {
    outline: none;
  }
`;

const Head = styled.div`
  position: sticky;
  top: 0;
  z-index: 1;
  display: grid;
  grid-template-columns: var(--columns);
  gap: 0 24px;
  align-items: center;
  height: ${HEAD}px;
  padding: 0 var(--edge);
  background: var(--panel);
  color: var(--dim);
  font-size: 13px;

  & > div {
    ${cut}
  }

  & > [data-end] {
    text-align: right;
  }

  & > [aria-sort] {
    color: var(--text);
  }

  & > div > button {
    height: 32px;
    ${media.mouse} {
      &:hover {
        color: var(--text);
      }
    }
  }

  ${Table}:focus-visible & [data-active] > button {
    outline: 2px solid var(--sand);
  }
`;

const Row = styled.div`
  position: absolute;
  right: 0;
  left: 0;
  display: grid;
  grid-template-columns: var(--columns);
  gap: 0 24px;
  align-items: center;
  height: var(--row);
  padding: 0 var(--edge);
  border-top: 1px solid color-mix(in srgb, var(--line), transparent 55%);

  &[data-open] {
    cursor: pointer;
    ${media.mouse} {
      &:hover {
        background: color-mix(in srgb, var(--raise), transparent 50%);
      }
    }
  }

  &[aria-selected="true"] {
    background: var(--raise);
    box-shadow: inset 4px 0 0 var(--sand);
  }

  ${Table}:focus-visible &[data-active]:not([data-on-action]) {
    outline: 2px solid var(--sand);
    outline-offset: -2px;
  }

  & > div {
    ${cut}
  }

  & > [data-main] {
    display: flex;
    align-items: center;
    gap: 12px;
    font-weight: 500;
    & > span {
      display: grid;
      min-width: 0;
    }
    & > span > span {
      ${cut}
    }
  }

  & > [data-end] {
    text-align: right;
  }
`;

const Under = styled.span`
  color: var(--dim);
  font-size: 13px;
  font-weight: 400;
  line-height: 20px;

  /* 哪一格是空的就跳过，不留下多余的逗号。 */
  & > span:not(:empty) ~ span:not(:empty)::before {
    content: "${() => t("，", ", ")}";
  }
`;

const Act = styled.button`
  height: 32px;
  color: var(--sand);

  ${media.mouse} {
    &:hover {
      text-decoration: underline;
      text-underline-offset: 3px;
    }
  }

  ${Table}:focus-visible &[data-active] {
    outline: 2px solid var(--sand);
    outline-offset: 2px;
  }

  ${media.touch} {
    height: 44px;
  }
`;

interface RowProps<T> {
  item: T;
  index: number;
  base: string;
  columns: readonly Column<T>[];
  lead: RowsProps<T>["lead"];
  action: RowsProps<T>["action"];
  phone: boolean;
  selected: boolean;
  /** 键盘正停在这一行：行上，还是行尾的动作上。 */
  active: false | "row" | "action";
  top: number;
  opens: boolean;
  onPress: (index: number, item: T) => void;
}

function RowView<T>({ item, index, base, columns, lead, action, phone, selected, active, top, opens, onPress }: RowProps<T>) {
  const act = action?.(item);
  const under = phone ? columns.filter((column) => column.phone === "under") : [];
  const shown = phone ? visible(columns) : columns;
  return (
    <Row
      role="row"
      id={`${base}-${index}`}
      aria-rowindex={index + 2}
      aria-selected={selected}
      data-active={active ? "" : undefined}
      data-on-action={active === "action" ? "" : undefined}
      data-open={opens ? "" : undefined}
      style={{ transform: `translateY(${top}px)` }}
      onClick={() => onPress(index, item)}
    >
      {shown.map((column, at) => (
        <div key={column.id} role="gridcell" data-main={at === 0 ? "" : undefined} data-end={column.align && ""}>
          {at === 0 ? (
            <>
              {lead?.(item)}
              <span>
                <span>{column.cell(item)}</span>
                {under.length > 0 && (
                  <Under>
                    {under.map((part) => (
                      <span key={part.id}>{part.cell(item)}</span>
                    ))}
                  </Under>
                )}
              </span>
            </>
          ) : (
            column.cell(item)
          )}
        </div>
      ))}
      {action && (
        <div role="gridcell" data-end="">
          {act && (
            <Act
              id={`${base}-${index}-action`}
              type="button"
              tabIndex={-1}
              aria-label={act.name}
              data-active={active === "action" ? "" : undefined}
              onClick={(event) => {
                event.stopPropagation();
                act.run();
              }}
            >
              {act.label}
            </Act>
          )}
        </div>
      )}
    </Row>
  );
}

const MemoRow = memo(RowView) as typeof RowView;

/** 手机上画在第一行和右边的那几列。 */
const visible = <T,>(columns: readonly Column<T>[]) =>
  columns.filter((column, index) => (column.phone ?? (index === 0 ? "main" : "none")) !== "none" && column.phone !== "under");

/** 自己会滚的那一层；不自己滚的表跟着外面最近的一层。 */
function scrollerOf(element: HTMLElement): HTMLElement {
  for (let at: HTMLElement | null = element; at; at = at.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(at).overflowY)) return at;
  }
  return document.documentElement;
}

export function Rows<T>({
  label,
  items,
  id,
  columns,
  lead,
  action,
  selected = null,
  onOpen,
  follow,
  sort,
  onSort,
  rowHeight,
  empty,
  onEnd,
  flow,
  ref,
  className,
}: RowsProps<T>) {
  const base = useId();
  const phone = usePhone();
  const table = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const [range, setRange] = useState<readonly [number, number]>([0, 24]);
  /** 键盘停在哪：-1 是标题那一行。`part` 是标题的第几列，或者行上（0）、行尾的动作（1）。 */
  const [at, setAt] = useState<{ row: number; part: number }>({ row: 0, part: 0 });
  const two = phone && columns.some((column) => column.phone === "under");
  const height = two ? 60 : (rowHeight ?? (phone ? 48 : 44));
  const shown = phone ? visible(columns) : columns;
  const sortable = shown.filter((column) => column.sortable && onSort);
  const chosen = selected === null ? -1 : items.findIndex((item) => id(item) === selected);
  const row = Math.min(at.row, items.length - 1);

  useImperativeHandle(ref, () => ({ focus: () => table.current?.focus({ preventScroll: true }) }), []);

  // 看得见哪几行。只有真的换了一截才重画。 / Re-render only when the visible slice changes.
  const latest = useRef({ count: items.length, height, onEnd });
  latest.current = { count: items.length, height, onEnd };
  const look = useCallback(() => {
    const list = body.current;
    if (!list) return;
    const { count, height, onEnd } = latest.current;
    const scroller = scrollerOf(list);
    const above = scroller.getBoundingClientRect().top - list.getBoundingClientRect().top;
    const from = Math.max(0, Math.floor(above / height / 4) * 4 - SPARE);
    const to = Math.min(count, Math.ceil((above + scroller.clientHeight) / height / 4) * 4 + SPARE);
    setRange((old) => (old[0] === from && old[1] === to ? old : [from, to]));
    if (onEnd && count > 0 && (above + scroller.clientHeight) / height > count - SPARE) onEnd();
  }, []);

  useLayoutEffect(() => {
    if (!body.current) return;
    const scroller = scrollerOf(body.current);
    look();
    scroller.addEventListener("scroll", look, { passive: true });
    const watch = new ResizeObserver(look);
    watch.observe(scroller);
    return () => {
      scroller.removeEventListener("scroll", look);
      watch.disconnect();
    };
  }, [look, flow]);
  useLayoutEffect(look, [look, items.length, height]);

  const reveal = (index: number) => {
    const list = body.current;
    if (!list) return;
    const scroller = scrollerOf(list);
    const top = index * height + list.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
    const room = scroller.clientHeight;
    if (top < HEAD) scroller.scrollTop += top - HEAD;
    else if (top + height > room) scroller.scrollTop += top + height - room;
    look();
  };

  // 从别处选中了一行（地图上点的人）：滚到看得见。 / Selected from elsewhere: bring it into view.
  useLayoutEffect(() => {
    if (chosen >= 0) {
      setAt({ row: chosen, part: 0 });
      reveal(chosen);
    }
    // 只在换了选中的那个时滚，数据每秒更新、重新排序时不动。
  }, [selected]);

  const press = useRef<(index: number, item: T) => void>(() => {});
  press.current = (index, item) => {
    setAt({ row: index, part: 0 });
    onOpen?.(item);
  };
  const onPress = useCallback((index: number, item: T) => press.current(index, item), []);

  const go = (next: number, part = 0) => {
    const to = Math.max(sortable.length ? -1 : 0, Math.min(items.length - 1, next));
    setAt({ row: to, part: to < 0 ? Math.min(part, sortable.length - 1) : part });
    if (to >= 0) {
      reveal(to);
      if (follow && onOpen && part === 0) onOpen(items[to]);
    }
  };
  const turn = (column: Column<T>) =>
    onSort?.({ by: column.id, down: sort?.by === column.id ? !sort.down : column.align === "end" });

  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.target !== event.currentTarget || event.altKey || event.ctrlKey || event.metaKey) return;
    const page = Math.max(1, Math.floor((scrollerOf(event.currentTarget).clientHeight - HEAD) / height) - 1);
    const heading = row < 0;
    const has = !heading && items.length > 0 && Boolean(action?.(items[row]));
    const move = {
      ArrowDown: () => go(row + 1),
      ArrowUp: () => go(row - 1),
      PageDown: () => go(row + page),
      PageUp: () => go(Math.max(0, row - page)),
      Home: () => go(0),
      End: () => go(items.length - 1),
      ArrowRight: () => (heading ? go(-1, at.part + 1) : has && setAt({ row, part: 1 })),
      ArrowLeft: () => (heading ? go(-1, Math.max(0, at.part - 1)) : setAt({ row, part: 0 })),
      Enter: () => {
        if (heading) turn(sortable[Math.min(at.part, sortable.length - 1)]);
        else if (at.part === 1 && has) action?.(items[row])?.run();
        else if (items[row]) onOpen?.(items[row]);
      },
    }[event.key === " " ? "Enter" : event.key];
    if (!move) return;
    event.preventDefault();
    move();
  };

  const tracks = useMemo(() => {
    const parts = shown.map((column, index) =>
      phone ? (index === 0 ? "minmax(0, 1fr)" : solid(column.width)) : fluid(column.width ?? "1fr"),
    );
    if (action) parts.push(phone ? "auto" : "72px");
    return parts.join(" ");
    // `shown` 每次都是新的，内容只看 columns 和 phone。
  }, [columns, phone, Boolean(action)]);

  if (items.length === 0) return <>{empty}</>;

  const headed = sortable[Math.min(at.part, sortable.length - 1)];
  const current = row < 0 ? headed && `${base}-head-${headed.id}` : `${base}-${row}${at.part ? "-action" : ""}`;
  const drawn: ReactNode[] = [];
  for (let index = range[0]; index < Math.min(range[1], items.length); index += 1) {
    const item = items[index];
    drawn.push(
      <MemoRow
        key={id(item)}
        item={item}
        index={index}
        base={base}
        columns={columns}
        lead={lead}
        action={action}
        phone={phone}
        selected={index === chosen}
        active={index === row && (at.part ? "action" : "row")}
        top={index * height}
        opens={Boolean(onOpen)}
        onPress={onPress}
      />,
    );
  }
  return (
    <Table
      ref={table}
      role="grid"
      aria-label={label}
      aria-rowcount={items.length + 1}
      aria-activedescendant={current}
      tabIndex={0}
      data-flow={flow ? "" : undefined}
      className={className}
      style={{ "--columns": tracks, "--row": `${height}px` } as CSSProperties}
      onKeyDown={keys}
    >
      <Head role="row" aria-rowindex={1}>
        {shown.map((column) => {
          const sorted = sort?.by === column.id;
          return (
            <div
              key={column.id}
              id={`${base}-head-${column.id}`}
              role="columnheader"
              data-end={column.align && ""}
              data-active={row < 0 && headed === column ? "" : undefined}
              aria-sort={sorted ? (sort.down ? "descending" : "ascending") : undefined}
            >
              {column.sortable && onSort ? (
                <button type="button" tabIndex={-1} onClick={() => turn(column)}>
                  {column.title}
                  {sorted && (sort.down ? " ↓" : " ↑")}
                </button>
              ) : (
                column.title
              )}
            </div>
          );
        })}
        {action && <div role="columnheader" aria-label={t("能做的", "Actions")} />}
      </Head>
      <div ref={body} role="rowgroup" style={{ position: "relative", height: items.length * height }}>
        {drawn}
      </div>
    </Table>
  );
}

/** `2fr` 这种要能缩到比内容窄，不然长名字会把别的列挤出去。 */
const fluid = (width: string) => (/^[\d.]+fr$/.test(width) ? `minmax(0, ${width})` : width);
/** 手机上除了第一列都不伸缩：写死了多宽就照它，不然跟着内容。 */
const solid = (width?: string) => (width && !width.endsWith("fr") ? width : "auto");
