// Original Hudson Highlands scene. Keep the seed, drawing order and 720 × 394 grid together.
export function relay(C) {
  const g = C.getContext("2d"),
    W = (C.width = 720),
    H = (C.height = 394);
  const bg = document.createElement("canvas");
  bg.width = W;
  bg.height = H;
  let c = bg.getContext("2d"),
    seed = 41521;
  function r() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 4294967296;
  }
  const floor = Math.floor,
    pi = Math.PI,
    sin = Math.sin,
    cos = Math.cos,
    abs = Math.abs;
  const box = (x, y, w, h, k) => {
    c.fillStyle = k;
    c.fillRect(floor(x), floor(y), Math.ceil(w), Math.ceil(h));
  };
  function line(x, y, a, b, k, s = 1) {
    let n = Math.ceil(Math.max(abs(x - a), abs(y - b)));
    for (let i = 0; i <= n; i++) box(x + ((a - x) * i) / n, y + ((b - y) * i) / n, s, s, k);
  }
  function circ(x, y, R, k) {
    for (let i = -R; i <= R; i++) {
      let w = Math.round(Math.sqrt(R * R - i * i));
      box(x - w, y + i, w * 2 + 1, 1, k);
    }
  }
  function glow(x, y, R, col) {
    let a = c.createRadialGradient(x, y, 0, x, y, R);
    a.addColorStop(0, col);
    a.addColorStop(1, "#ff133300");
    box(x - R, y - R, R * 2, R * 2, a);
  }
  let ink = "#09080d",
    dark = "#160c15",
    red = "#ff324c",
    pale = "#ffac93",
    horizon = 264,
    lights = [];
  let sky = c.createLinearGradient(0, 0, 0, horizon);
  ["#08080d", "#190c17", "#490e20", "#ab132e", "#ff4350"].forEach((k, i) => sky.addColorStop(i / 4, k));
  box(0, 0, W, H, sky);
  glow(515, 144, 175, "#ff113b99");
  for (let i = 0; i < 1230; i++) {
    let x = r() * W,
      y = r() * 170;
    box(x, y, 1, 1, "rgba(255,180,170," + (r() ** 4 * 0.9 + 0.05) + ")");
    if (i % 58 == 0) lights.push([x, y, r() * 6]);
  }
  for (let i = 0; i < 40; i++) {
    let x = r() * W,
      y = 22 + r() * 165;
    for (let j = 0; j < 26; j++) {
      let a = r() * 85 - 42;
      box(x + a, y + r() * (43 - abs(a)) * 0.24, 2 + r() * 35, 1, "#08071028");
    }
  }
  function arc(x, y, R, a, b, color, lw = 1) {
    for (let t = a; t < b; t += 0.38 / R) box(x + R * cos(t), y + R * sin(t), lw, lw, color);
  }
  // A dark body in transit across the red light.
  let X = 504,
    Y = 141;
  circ(X, Y, 76, "#ff3349");
  circ(X - 10, Y - 10, 69, "#1a0912");
  for (let i = 0; i < 20000; i++) {
    let x = r() * 154 - 77,
      y = r() * 154 - 77;
    if (x * x + y * y < 76 ** 2) {
      let t = Math.hypot(x + 10, y + 10);
      if (t < 68 && r() < Math.pow(t / 69, 12)) box(X + x, Y + y, 1, 1, "#902037");
      if (t > 69 && r() < 0.32) box(X + x, Y + y, 1, 1, "#ffc28d44");
    }
  }
  arc(X, Y, 76, 0, 2 * pi, "#ff7069");
  arc(X, Y, 78, 0.1, 2.23, "#fb344f");
  arc(X, Y, 82, 1.32, 2.88, "#fe3b5680");
  for (let i = 0; i < 150; i++) {
    let y = r() * 135 + 80,
      x = X + (r() > 0.5 ? -1 : 1) * (r() * 80 + 36);
    box(x, y, 1 + r() * 51, 1, r() > 0.4 ? "#ff28445e" : "#0d071346");
  }
  for (let i = 0; i < 26; i++) {
    let x = 330 + r() * 425,
      y = 145 + r() * 60;
    for (let j = 0; j < 30; j++) box(x + r() * 83, y + r() * 5, 1 + r() * 37, 1, "#f21e3e22");
  }
  function tree(x, y, h, k) {
    box(x, y - h, 1, h, k);
    for (let j = 1; j < h; j++) {
      let w = j * (0.05 + 0.14 * r()) * (0.87 + 0.23 * sin(j));
      box(x - w, y - h + j, w * 2, 1, k);
    }
  }
  function ridge(pts, k, trees, shine) {
    let noise = 0;
    for (let x = 0, i = 0; x < W; x++) {
      while (pts[i + 1][0] < x) i++;
      let [a, b] = pts[i],
        [d, e] = pts[i + 1];
      noise = 0.81 * noise + 2 * r() - 1;
      let y = floor(b + ((e - b) * (x - a)) / (d - a) + noise + 1.6 * sin(x * 0.32) + 1.8 * sin(x * 0.11));
      box(x, y, 1, H - y, k);
      if (trees && r() < 0.7) tree(x, y + 1, 2 + trees * r() ** 3, k);
      if (shine && r() < 0.76) for (let n = 0; n < 5; n++) box(x, y + n * 2 + r() * 7, 1 + r() * 4, 1, shine);
    }
  }
  ridge(
    [
      [0, 210],
      [310, 180],
      [370, 160],
      [411, 190],
      [458, 169],
      [482, 187],
      [533, 158],
      [559, 168],
      [612, 135],
      [720, 160],
    ],
    "#b31e36",
    0,
    "#ff62552d",
  );
  ridge(
    [
      [0, 186],
      [339, 206],
      [427, 175],
      [485, 213],
      [535, 184],
      [553, 195],
      [593, 172],
      [626, 203],
      [720, 153],
    ],
    "#821328",
    1,
    "#ff515d52",
  );
  ridge(
    [
      [0, 233],
      [392, 190],
      [471, 227],
      [515, 209],
      [565, 226],
      [637, 167],
      [688, 146],
      [720, 135],
    ],
    "#480f22",
    3,
    "#fc33464a",
  );
  ridge(
    [
      [0, 235],
      [260, 155],
      [352, 183],
      [389, 209],
      [421, 218],
      [482, 241],
      [541, 234],
      [590, 206],
      [635, 218],
      [720, 170],
    ],
    "#270e1a",
    5,
    "#eb2d4b35",
  );
  ridge(
    [
      [0, 244],
      [360, 214],
      [407, 239],
      [450, 255],
      [513, 249],
      [560, 252],
      [604, 237],
      [720, 219],
    ],
    "#140b15",
    4,
  );
  for (let i = 0; i < 172; i++) {
    let x = 389 + r() * 302,
      y = horizon - 2 - r() ** 2 * 11;
    box(x, y, 1 + r() * 1.5, 1, r() > 0.74 ? pale : "#b6263c");
  }
  function station(x, y, s) {
    const P = (a, b) => [x + a * s, y + b * s],
      L = (a, b, d, e, k = ink, w = 1) => line(...P(a, b), ...P(d, e), k, w),
      B = (a, b, d, e, k = ink) => box(...P(a, b), d * s, e * s, k);
    // stepped observatory base
    B(-39, -7, 80, 10);
    B(-27, -14, 46, 8);
    B(-18, -19, 26, 10);
    B(-36, -10, 13, 4);
    L(-27, -14, 9, -14, red);
    L(-39, -7, -25, -7, "#cc1a38");
    L(-18, -19, -14, -19, red);
    for (let i = 0; i < 12; i++) B(-26 + i * 4, -11, 2, 2, r() > 0.5 ? red : "#651426");
    for (let i = 0; i < 7; i++) B(20 + i * 3, -5, 1, 3, "#892030");
    for (let a of [-29, 27, 30]) {
      let t = a == 27 ? -41 : -24;
      L(a, -5, a, t);
      B(a, t, 1, 2, red);
    }
    for (let i = -1; i <= 1; i += 2) {
      L(0, -36, i * 16, -10, ink, 3 * s);
      L(0, -37, i * 11, -13, ink);
      L(i * 12, -17, -i * 6, -25, ink, 2);
      L(i * 4, -29, -i * 7, -21, ink);
    }
    B(-4, -38, 8, 17);
    L(-3, -24, -3, -33, "#912039");
    // reflector is a rotated parabolic segment
    let Q = (u, v) => [0.843 * u + 0.538 * v, -49 - 0.538 * u + 0.843 * v];
    for (let u = -34; u <= 34; u += 0.27) {
      let h = 17 * (1 - (u * u) / 1156);
      L(...Q(u, 0), ...Q(u, h), ink);
    }
    for (let i = 0; i < 8; i++) {
      let u = -31 + 7 * i;
      L(...Q(u, 1), ...Q(u + 7, 14 * (1 - (u * u) / 1156)), "#3e1020");
    }
    for (let u of [-31, -6, 29]) L(...Q(u, 0), ...Q(0, -29), ink, Math.max(1, s));
    L(...Q(-34, 0), ...Q(34, 0), "#fb4356");
    L(...Q(-34, 1), ...Q(34, 1), "#48091b");
    L(...Q(0, -31), ...Q(0, -26), ink, 3 * s);
    let [a, b] = Q(0, -31);
    return P(a, b);
  }
  let B = station(464, 259, 0.55);
  let water = c.createLinearGradient(0, horizon, 0, 365);
  water.addColorStop(0, "#791328");
  water.addColorStop(1, "#0b0911");
  box(0, horizon, W, 137, water);
  for (let i = 0; i < 5700; i++) {
    let x = r() * W,
      y = horizon + r() * 114;
    box(x, y, 1 + r() * 15, 1, r() < 0.5 ? "#09091176" : "#180c141f");
    if (abs(x - 491) < 16 + r() ** 2 * 60) box(x, y, 1 + r() * 12, 1, r() < 0.5 ? "#fa274061" : "#ff616246");
  }
  ridge(
    [
      [0, 131],
      [197, 181],
      [268, 211],
      [323, 257],
      [380, 282],
      [414, 304],
      [466, 346],
      [520, 380],
      [570, 364],
      [612, 310],
      [660, 287],
      [720, 224],
    ],
    "#170b15",
    10,
  );
  ridge(
    [
      [0, 240],
      [215, 211],
      [335, 274],
      [370, 314],
      [439, 338],
      [515, 395],
      [580, 338],
      [605, 299],
      [633, 277],
      [685, 267],
      [720, 255],
    ],
    ink,
    16,
  );
  let A = station(353, 293, 1.06),
    D = station(628, 281, 1.82);
  for (let j of [0, 1])
    for (let i = 0; i < 60; i++) {
      let x = j ? 590 + r() * 171 : 240 + r() * 157;
      tree(x, 350 + r() * 62, 28 + r() ** 2 * 76, "#08080c");
    }
  for (let i = 0; i < 87000; i++) {
    let x = r() * W,
      y = r() * H;
    box(x, y, 1, 1, r() < 0.5 ? "#05060c16" : "#ffe4d409");
  }
  const path = (a, b, t) => [
    a[0] + (b[0] - a[0]) * t,
    a[1] + (b[1] - a[1]) * t - sin(pi * t) * (0.3 * (b[0] - a[0])),
  ];
  for (let [a, b] of [
    [A, B],
    [B, D],
  ])
    for (let i = 0; i < 130; i += 3) box(...path(a, b, i / 130), 1, 1, "#ff927d9c");
  let tracks = Array.from({ length: 100 }, () => [
    r() * 185 + 395,
    r() * 92 + 265,
    2 + r() * 12,
    r() * 2 * pi,
  ]);
  return function frame(t, mode) {
    c = g;
    c.drawImage(bg, 0, 0);
    let ph = t * 2 * pi;
    for (let [x, y, v] of lights) {
      c.globalAlpha = 0.5 + 0.48 * cos(ph + v);
      box(x, y, 1, 1, pale);
      if (v < 1) {
        box(x - 1, y, 3, 1, "#ff9999aa");
        box(x, y - 1, 1, 3, "#ff9999aa");
      }
    }
    for (let [x, y, w, f] of tracks) {
      c.globalAlpha = 0.24 + 0.22 * cos(2 * ph + f);
      box(x + sin(ph + f) * 6, y, w, 1, "#fe485f");
    }
    c.globalAlpha = 1;
    for (let i = 0; i < 3; i++) {
      let [x, y] = [A, B, D][i];
      glow(x, y, 10, "#ff1238dd");
      box(x - 1, y - 1, 3, 3, red);
      box(x, y, 1, 1, "#ffede4");
    }
    let pending = mode == 1,
      back = t > 0.58,
      phase = back ? (t - 0.58) / 0.38 : t / 0.38;
    if (pending && back) phase = 1.3;
    if (phase <= 1) {
      for (let i = 0; i < 55; i++) {
        let f = phase * 2 - i / 120;
        if (f < 0) continue;
        let d = back ? 2 - f : f;
        let [x, y] = d <= 1 ? path(A, B, d) : path(B, D, d - 1);
        c.globalAlpha = (1 - i / 55) ** 1.3;
        box(x - 1, y - 1, 3, 3, red);
        box(x, y, 1, 1, pale);
        if (i === 0) {
          glow(x, y, 16, "#ff0e38aa");
          circ(x, y, 2, "#fffded");
        }
      }
      c.globalAlpha = 1;
    }
    for (let [at, pt] of [
      [0, A],
      [0.19, B],
      [0.38, D],
      [0.77, B],
      [0.96, A],
    ]) {
      let u = (t - at + 1) % 1;
      if (pending && at > 0.58) continue;
      if (u < 0.16) {
        let [x, y] = pt;
        c.globalAlpha = (1 - u / 0.16) ** 2;
        arc(x, y, 4 + u * 208, 0, pi * 2, "#ff816f");
        glow(x, y, 33, "#ff002fc0");
        c.globalAlpha = 1;
      }
    }
    if ((mode == 1 && t > 0.38) || (!back && t > 0.38)) {
      glow(...D, 19, "#ff1a32aa");
      arc(...D, 6, 0, pi * 2, pale);
    }
  };
}
