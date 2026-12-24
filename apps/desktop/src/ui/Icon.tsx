import { memo } from "react";
import styled from "styled-components";

import { avatarOf } from "../art/avatar";
import { type GlyphName, Item, type ItemName, Sprite, type ThingName } from "../art/Pix";

export type IconName = ItemName | GlyphName | ThingName | "head" | "grass";

interface IconProps {
  name: IconName;
  /** 一格画成几个美术像素大，缺省 1：彩色图标 32 像素见方，单色符号 16。2.5 也行，快捷栏用。 */
  dots?: number;
  className?: string;
}

/** 像素图标。彩色的有自己的颜色，单色的跟着文字走。旁边有字或者按钮有名字，所以不念。 */
export const Icon = memo(function Icon({ name, dots = 1, className }: IconProps) {
  if (name === "grass") return <Item name="grass" scale={dots * 2} className={className} />;
  return <Sprite name={name} size={`calc(var(--dot) * ${name === "head" ? dots * 2 : dots})`} className={className} />;
});

const Portrait = styled.img`
  flex: none;
  image-rendering: pixelated;
  outline: 2px solid #000000;
`;

export interface HeadProps {
  /** 玩家的 UUID，同一个人永远是同一张脸。 */
  id: string;
  /** 8 的倍数，像素才是方的。缺省 40。 */
  size?: 16 | 24 | 32 | 40 | 48 | 56 | 64;
  /** 旁边没有写名字时给，读屏会念。 / Give the name when it is not written next to the face. */
  name?: string;
  /** 不在线：褪色。 */
  away?: boolean;
  className?: string;
}

/** 玩家头像，按 UUID 画出来，不联网。放在 `Rows`、`Slot` 里时，鼠标放上去会摇头。 */
export const Head = memo(function Head({ id, size = 40, name = "", away, className }: HeadProps) {
  return (
    <Portrait
      className={className}
      data-head
      src={avatarOf(id)}
      alt={name}
      width={size}
      height={size}
      draggable={false}
      style={away ? { filter: "grayscale(0.8) brightness(0.8)" } : undefined}
    />
  );
});
