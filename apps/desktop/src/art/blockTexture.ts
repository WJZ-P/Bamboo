/** Pages 和桌面共用的 16×16 材质。每行从左到右，以 "!" 表示调色板的第一项。 */
export function blockTexture({ palette, rows }: { palette: string[]; rows: string[] }) {
  const colors = palette.map((hex) => Number.parseInt(hex, 16));
  return (x: number, y: number) => colors[rows[y].charCodeAt(x) - 33];
}
