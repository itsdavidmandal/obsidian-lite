// Graph view: every note is a dot, every link a line. Built only when opened.
export type GraphData = { nodes: string[]; edges: [number, number][] };

export function showGraph(dlg: HTMLDialogElement, g: GraphData, current: string | null, open: (path: string) => void) {
  dlg.showModal();
  const cv = dlg.querySelector("canvas")!;
  const dpr = devicePixelRatio || 1;
  cv.width = cv.clientWidth * dpr;
  cv.height = cv.clientHeight * dpr;
  const ctx = cv.getContext("2d")!;
  const fg = getComputedStyle(dlg).color;
  const accent = "#8b5cf6";

  const n = g.nodes.length;
  const names = g.nodes.map((p) => p.split("/").pop()!.replace(/\.md$/, ""));
  const deg = new Float32Array(n);
  for (const [a, b] of g.edges) (deg[a]++, deg[b]++);
  const [x, y, vx, vy] = [0, 0, 0, 0].map(() => new Float32Array(n));
  for (let i = 0; i < n; i++) {
    const r = 12 * Math.sqrt(i), t = i * 2.4; // start on a spiral so the layout settles fast
    x[i] = r * Math.cos(t);
    y[i] = r * Math.sin(t);
  }
  let scale = 1, ox = cv.width / 2, oy = cv.height / 2;
  let userMoved = false; // until the user zooms or pans, keep the whole graph in view

  function fit() {
    if (!n) return;
    let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
    for (let i = 0; i < n; i++) (x0 = Math.min(x0, x[i])), (x1 = Math.max(x1, x[i])), (y0 = Math.min(y0, y[i])), (y1 = Math.max(y1, y[i]));
    const pad = 60 * dpr;
    scale = Math.min((cv.width - 2 * pad) / Math.max(x1 - x0, 1), (cv.height - 2 * pad) / Math.max(y1 - y0, 1), 3 * dpr);
    ox = cv.width / 2 - ((x0 + x1) / 2) * scale;
    oy = cv.height / 2 - ((y0 + y1) / 2) * scale;
  }
  const radius = (i: number) => 3 + Math.sqrt(deg[i]);

  // ponytail: O(n²) repulsion, smooth to ~2k notes; use a Barnes–Hut quadtree beyond that
  function tick() {
    for (let i = 0; i < n; i++)
      for (let j = i + 1; j < n; j++) {
        const dx = x[i] - x[j], dy = y[i] - y[j], d2 = dx * dx + dy * dy + 0.01, f = 400 / d2;
        vx[i] += dx * f; vy[i] += dy * f; vx[j] -= dx * f; vy[j] -= dy * f;
      }
    for (const [a, b] of g.edges) {
      const dx = x[b] - x[a], dy = y[b] - y[a], d = Math.sqrt(dx * dx + dy * dy) || 1, f = ((d - 50) / d) * 0.03;
      vx[a] += dx * f; vy[a] += dy * f; vx[b] -= dx * f; vy[b] -= dy * f;
    }
    for (let i = 0; i < n; i++) {
      vx[i] = (vx[i] - x[i] * 0.003) * 0.8;
      vy[i] = (vy[i] - y[i] * 0.003) * 0.8;
      x[i] += Math.max(-20, Math.min(20, vx[i]));
      y[i] += Math.max(-20, Math.min(20, vy[i]));
    }
  }

  function draw() {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, cv.width, cv.height);
    ctx.setTransform(scale, 0, 0, scale, ox, oy);
    ctx.globalAlpha = 0.3;
    ctx.strokeStyle = fg;
    ctx.lineWidth = 1 / scale;
    ctx.beginPath();
    for (const [a, b] of g.edges) (ctx.moveTo(x[a], y[a]), ctx.lineTo(x[b], y[b]));
    ctx.stroke();
    ctx.globalAlpha = 1;
    const labels = scale > 1.1 || n < 80;
    ctx.font = `${(12 * dpr) / scale}px system-ui, sans-serif`;
    for (let i = 0; i < n; i++) {
      const isCurrent = g.nodes[i] === current;
      ctx.fillStyle = isCurrent ? accent : fg;
      ctx.beginPath();
      ctx.arc(x[i], y[i], radius(i), 0, Math.PI * 2);
      ctx.fill();
      if (labels || isCurrent) ctx.fillText(names[i], x[i] + radius(i) + 2, y[i] + (4 * dpr) / scale);
    }
  }

  let frames = 0;
  const loop = () => {
    if (!dlg.open) return;
    tick();
    if (!userMoved) fit();
    draw();
    if (++frames < 300) requestAnimationFrame(loop);
  };
  loop();

  // Handlers are assigned (not added), so reopening the graph doesn't stack them.
  const at = (e: MouseEvent) => [e.offsetX * dpr, e.offsetY * dpr];
  cv.onwheel = (e) => {
    e.preventDefault();
    userMoved = true;
    const [mx, my] = at(e), k = Math.exp(-e.deltaY * 0.0015);
    ox = mx - (mx - ox) * k;
    oy = my - (my - oy) * k;
    scale *= k;
    draw();
  };
  let drag: { x: number; y: number; moved: boolean } | null = null;
  cv.onpointerdown = (e) => (drag = { x: e.clientX, y: e.clientY, moved: false });
  cv.onpointermove = (e) => {
    if (!drag || !e.buttons) return;
    ox += (e.clientX - drag.x) * dpr;
    oy += (e.clientY - drag.y) * dpr;
    drag.moved ||= Math.abs(e.clientX - drag.x) + Math.abs(e.clientY - drag.y) > 2;
    userMoved = true;
    drag.x = e.clientX;
    drag.y = e.clientY;
    draw();
  };
  cv.onpointerup = (e) => {
    const clicked = drag && !drag.moved;
    drag = null;
    if (!clicked) return;
    const [mx, my] = at(e), wx = (mx - ox) / scale, wy = (my - oy) / scale;
    let best = -1, bestD = Infinity;
    for (let i = 0; i < n; i++) {
      const d = Math.hypot(x[i] - wx, y[i] - wy);
      if (d < bestD) (best = i), (bestD = d);
    }
    if (best >= 0 && bestD <= radius(best) + 6 / scale) {
      dlg.close();
      open(g.nodes[best]);
    }
  };
}
