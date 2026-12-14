// Reuse the same geometry for the static illustration and every scroll position.
export function connectionPaths(progress: number) {
  // Each fork doubles the connections and halves the distance between lanes.
  const forks: number[] = [];
  for (let i = 0; i < 6; i++) {
    const start = .04 + i * .16;
    if (progress <= start) break;
    const t = Math.min(1, (progress - start) / .12);
    forks.push(112 / 2 ** i * t * t * (3 - 2 * t));
  }
  const count = 2 ** forks.length;
  return Array.from({ length: count }, (_, i) => {
    let path = 'M0 0H50';
    let group = count;
    for (const offset of forks) {
      const dy = i % group < group / 2 ? -offset : offset;
      path += `c75 0 75 ${dy} 150 ${dy}`;
      group /= 2;
    }
    return path + 'H1000';
  });
}
