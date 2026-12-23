import { memo } from "react";
import styled from "styled-components";

import { avatarOf } from "../art/avatar";
import { type GlyphName, type ItemName, Sprite } from "../art/Pix";

export type IconName = ItemName | GlyphName | "head";

interface IconProps {
  name: IconName;
  /** 一格画成几个美术像素大，缺省 1：彩色图标 32 像素见方，单色符号 16。 */
  dots?: number;
  className?: string;
}

/** 像素图标。彩色的有自己的颜色，单色的跟着文字走。旁边有字或者按钮有名字，所以不念。 */
export const Icon = memo(function Icon({ name, dots = 1, className }: IconProps) {
  return <Sprite name={name} size={`calc(var(--dot) * ${name === "head" ? dots * 2 : dots})`} className={className} />;
});

const Portrait = styled.img`
  flex: none;
  image-rendering: pixelated;
`;

interface FaceProps {
  /** 玩家的 UUID，同一个人永远是同一张脸。 */
  id: string;
  /** 8 的倍数，像素才是方的。 */
  size?: 16 | 24 | 32 | 40 | 48 | 64;
  /** 旁边没有写名字时给，读屏会念。 / Give the name when it is not written next to the face. */
  name?: string;
  className?: string;
}

/** 玩家头像，按 UUID 画出来，不联网。 */
export const Face = memo(function Face({ id, size = 24, name = "", className }: FaceProps) {
  return (
    <Portrait className={className} src={avatarOf(id)} alt={name} title={name || undefined} width={size} height={size} draggable={false} />
  );
});
