// Combine equal-colour dial ticks into one path per colour at build time.
export function ticks(count: number, outer: number, inner: number, include: (i: number) => boolean) {
  const paths = [];
  for (let i = 0; i < count; i++) {
    if (!include(i)) continue;
    const angle = i * 2 * Math.PI / count;
    const point = (r: number) => `${(200 + Math.sin(angle) * r).toFixed(2)} ${(200 - Math.cos(angle) * r).toFixed(2)}`;
    paths.push(`M${point(outer)}L${point(inner)}`);
  }
  return paths.join('');
}
