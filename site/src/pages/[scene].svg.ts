// Build a stepped vector landscape at compile time. Keep the horizon low behind the queue.
export function getStaticPaths() {
  return ['valley', 'valley-portrait'].map(scene => ({ params: { scene } }));
}

export function GET({ params }: { params: { scene: string } }) {
  const portrait = params.scene === 'valley-portrait';
  const w = 640, h = portrait ? 900 : 240;
  let seed = 130;
  const random = () => ((seed = Math.imul(1664525, seed) + 1013904223 >>> 0) / 2 ** 32);
  const range = (n: number) => Math.floor(random() * n);
  const paths = ['<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%" shape-rendering="crispEdges">'];
  function path(color: string, d: string) {
    paths.push(`<path fill="#${color}" d="${d}"/>`);
  }
  function line(y: number, x: number, length: number) {
    return `M${x} ${y}h${length}v1H${x}z`;
  }
  // Horizontal scan lines give the sun and clouds the same grid as the mascot.
  function disk(x: number, y: number, r: number, color: string) {
    // Keep the sun circular while the terrain fills the available width and height.
    const size = 2 * r;
    paths.push(`<svg x="${100 * (x-r)/w}%" y="${100 * (y-r)/h}%" width="${100 * size/w}%" height="${100 * size/h}%" viewBox="${x-r} ${y-r} ${size} ${size}">`);
    let d = '';
    for (let j = -r + 1; j < r; j++) {
      const dx = Math.round(Math.sqrt(r * r - j * j));
      d += line(y + j, x - dx, 2 * dx);
    }
    path(color, d);
    paths.push('</svg>');
  }
  if (portrait) disk(489, 96, 55, 'c6f36d');
  else disk(553, 61, 27, 'c6f36d');
  paths.push(`<svg viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">`);
  const cloud = 'h10v-2h6v-2h4v-4h4v-2h10v2h4v4h8v2h6v1h3v1h11v2H0z';
  for (const [x,y,k] of portrait ? [[-24,82,3],[152,126,1],[350,111,2],[559,54,2],[474,142,2]] : [[-18,41,2],[88,70,1],[478,85,1],[587,40,1],[524,77,1],[129,34,1]]) {
    paths.push(`<g transform="translate(${x} ${y}) scale(${k})"><path fill="white" d="M0 0${cloud}M14 5h19v1H14zM39 5h6v1h-6z"/></g>`);
  }
  for (const [x,y] of portrait ? [[130,56],[168,73],[187,52],[212,37],[551,92],[573,87]] : [[58,36],[69,29],[81,32],[93,20],[583,52],[597,46]]) {
    paths.push(`<g transform="translate(${x} ${y}) scale(${portrait ? 2 : 1})">`);
    path('474938', `M0 0h2v1h2v-1h2v-1h2v1h-2v1h-2v1h-2v-1h-2z`);
    paths.push('</g>');
  }
  type Point = [number, number];
  function ridge(points: Point[], color: string, detail: number, drop: number) {
    let i = 1, noise = 0, d = '', lastX = 0;
    const heights: number[] = [];
    for (let x = 0; x <= w; x++) {
      if (x > points[i][0]) i++;
      const [a,b] = points[i-1], [c,e] = points[i];
      noise = noise * .8 + (random() - .5) * detail;
      const y = (portrait ? drop : 0) + Math.round(b + (e-b) * (x-a)/(c-a) + noise);
      if (!x) d = 'M0 ' + y;
      else if (heights[x-1] !== y) {
        d += 'h' + (x - lastX) + 'v' + (y - heights[x-1]);
        lastX = x;
      }
      heights.push(y);
    }
    path(color, d + `H640V${h}H0Z`);
    return heights;
  }
  const far = ridge([[0,93],[46,58],[65,80],[76,74],[109,98],[135,82],[216,145],[390,147],[487,98],[511,106],[548,78],[568,92],[612,62],[640,87]], 'd4dab6', 2, 76);
  // Broken sunlit faces follow the peaks.
  for (const [x,span] of [[46,33],[76,16],[135,32],[487,27],[548,28],[612,40]]) {
    let d = '';
    for (let i=0; i<span; i++) {
      const start = far[x-i];
      const length = Math.round((1 - i/span) * 21 * (.75 + .4*Math.cos(i*.74)) + range(5));
      d += `M${x-i} ${start}h1v${length}h-1z`;
    }
    path('e9ebd5',d);
  }
  ridge([[0,75],[39,104],[59,94],[88,115],[122,103],[197,147],[368,161],[503,125],[560,103],[574,109],[640,80]], 'b7c592', 1.8, 96);
  ridge([[0,104],[37,128],[87,120],[145,145],[350,171],[497,148],[559,117],[596,128],[640,105]], '95ac75', 1.2, 132);
  function lake(y: number) {
    path('e6edc9', `M0 ${y}H640V${h}H0z`);
    for (const color of ['faffea','c3d49e','ffffff']) {
      let d = '';
      for (let i=0;i<66;i++) d += line(y + range(h-y),range(w),4 + range(44));
      path(color,d);
    }
  }
  if (!portrait) lake(161);
  function trees(heights: number[], color: string, min: number, max: number, step: number) {
    let d = '';
    // Each closed branch returns to its start. Store small deltas between branches.
    let prevX = 0, prevY = 0;
    const branch = (x: number, y: number, width: number, height: number) => {
      d += `m${x-prevX} ${y-prevY}h${width}v${height}h-${width}z`;
      prevX = x;
      prevY = y;
    };
    for (let x=0; x<w; x+=step + range(step)) {
      if (heights[x] > h || x > 245 && x < 395) continue;
      const size = min + range(max - min);
      const top = heights[x] - size;
      branch(x,top,1,size+1);
      for (let i=2;i<size*.91;i+=2) {
        const r = Math.round(i * (.14 + .13 * random()));
        if (r) branch(x-r,top+i,r*2+1,2);
      }
    }
    path(color,d);
  }
  const mid = ridge([[0,124],[42,145],[80,149],[117,169],[183,181],[221,243],[409,243],[499,175],[560,158],[640,124]], '627e51', .85, 186);
  trees(mid, '627e51', 3, 14, 2);
  const shore = ridge([[0,145],[64,174],[147,185],[187,210],[269,241],[383,241],[455,198],[570,171],[640,142]], '384e37', .94, 286);
  trees(shore, '384e37', 8, 30, 4);
  if (portrait) lake(636);
  const front = ridge(portrait ? [[0,54],[70,96],[121,178],[178,213],[246,349],[396,349],[480,219],[528,188],[586,85],[640,40]] : [[0,170],[50,194],[110,203],[169,220],[240,231],[361,236],[449,212],[546,201],[640,161]], '202d22', 1, 558);
  trees(front,'202d22', 12, portrait ? 86 : 46, 9);
  const near = ridge([[0,197],[63,214],[113,216],[152,228],[220,232],[281,243],[370,243],[465,229],[521,205],[581,203],[640,190]], '111110', 1.25, 660);
  trees(near,'111110',18,58,14);
  // Flecks of lime among the dark trees.
  let lights = '';
  for (let i=0; i<90; i++) {
    const x = range(w), y = near[x] - range(38);
    if (x > 204 && x < 436) continue;
    lights += line(y,x,1 + range(2));
    if (i % 9 === 0) lights += `M${x} ${y-2}v5h1v-5z` + line(y,x-2,5);
  }
  path('c6f36d', lights);
  return new Response(paths.join('') + '</svg></svg>', { headers: { 'Content-Type': 'image/svg+xml' } });
}
