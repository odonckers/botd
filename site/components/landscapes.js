// Hudson Highlands gallery, botd-scenes.html (416 × 244, eight seconds).
// Keep the original seeds, primitive coordinates and paint order. Each mount
// builds only its own static field. Moving details paint over that cache.
import { relay } from "./relay.js";

export function painter(name, view) {
  if (name === "botd") {
    const frame = relay(view);
    return (phase) => frame(phase, 0);
  }
  const w = 416,
    h = 244,
    night = "#08080e",
    black = "#06060b",
    deep = "#170d18",
    wine = "#3e1021",
    clay = "#801630",
    light = "#ff475e",
    snow = "#ffdad0",
    warm = "#ff947e",
    fire = "#dc1f3a",
    tau = Math.PI * 2;
  const { floor: F, cos: co, sin: si, abs: ab, round: rn, pow: pw } = Math;
  function canvas(a = w, b = h) {
    let v = document.createElement("canvas");
    v.width = a;
    v.height = b;
    return v;
  }
  let p,
    seedZ = 6;
  const rand = () =>
    (seedZ = (Math.imul(1664525, seedZ) + 1013904223) >>> 0) / 4294967296;
  const I = (n) => F(rand() * n);
  function b(x, y, s, v, col) {
    p.fillStyle = col;
    p.fillRect(F(x), F(y), Math.ceil(s), Math.ceil(v));
  }
  function l(x, y, a, e, k = black, d = 1) {
    let n = Math.max(1, Math.ceil(Math.max(ab(x - a), ab(y - e))));
    for (let j = 0; j <= n; j++)
      b(rn(x + ((a - x) * j) / n), rn(y + ((e - y) * j) / n), d, d, k);
  }
  function dot(x, y, s, k) {
    for (let i = -s; i <= s; i++) {
      let a = rn(Math.sqrt(s * s - i * i));
      b(x - a, y + i, a * 2 + 1, 1, k);
    }
  }
  function ring(x, y, r, k, begin = 0, end = tau, d = 1) {
    for (let a = begin; a < end; a += 0.55 / r)
      b(rn(x + co(a) * r), rn(y + si(a) * r), d, d, k);
  }
  function halo(x, y, r, k = "#fd183b88") {
    let z = p.createRadialGradient(x, y, 0, x, y, r);
    z.addColorStop(0, k);
    z.addColorStop(1, "#ff113300");
    b(x - r, y - r, r * 2, r * 2, z);
  }
  function beacon(x, y, size = 10) {
    halo(x, y, size, "#ff153cbb");
    b(x - 1, y - 1, 3, 3, light);
    b(x, y, 1, 1, snow);
  }
  function fade(y, a, colors) {
    let z = p.createLinearGradient(0, y, 0, a);
    colors.forEach((k, i) => z.addColorStop(i / (colors.length - 1), k));
    b(0, y, w, a - y, z);
  }
  function noise(n) {
    for (let i = 0; i < n; i++)
      b(I(w), I(h), 1, 1, rand() < 0.53 ? "#04041722" : "#ffb9b51d");
  }
  function text(s, x, y, k, size, family = "DM Mono, monospace") {
    p.fillStyle = k;
    p.font = size + "px " + family;
    p.fillText(s, x, y);
  }
  function sky(x, y, R, hy) {
    fade(0, hy, [night, "#320d1d", "#95162f", "#ff4551"]);
    halo(x, y, R * 2.6);
    for (let i = 0; i < 500; i++)
      b(I(w), I(hy * 0.8), 1, 1, rand() < 0.08 ? "#feb398cc" : "#ffe0de40");
    dot(x, y, R, light);
    dot(x - R * 0.14, y - R * 0.14, rn(R * 0.9), "#220a17");
    ring(x, y, R, "#ff6971");
    ring(x, y, R + 3, "#ec3142ba", 0.25, 2.21);
    for (let i = 0; i < R * 37; i++) {
      let a = rand() * tau,
        f = R * (1 - rand() ** 3 * 0.21);
      b(x + co(a) * f, y + si(a) * f, 1, 1, "#ff8d803d");
    }
    for (let i = 0; i < 115; i++) {
      let yy = I(hy),
        xx = I(w);
      for (let j = 0; j < 9; j++)
        b(
          xx + I(30),
          yy + I(4),
          I(41) + 1,
          1,
          j % 2 ? "#0c041330" : "#fe425421",
        );
    }
  }
  function peak(y, amp, k, tr, off = 0) {
    let e = 0;
    for (let x = 0; x < w; x++) {
      e = e * 0.84 + rand() * 2.6 - 1.3;
      let z = F(
        y +
          amp *
            (0.57 * si(x * 0.029 + off) +
              0.27 * si(x * 0.062 - 2 * off) +
              0.13 * co(x * 0.149 + off)) +
          e,
      );
      b(x, z, 1, h - z, k);
      if (tr && rand() < 0.61) pine(x, z + 1, 2 + I(tr), k);
    }
  }
  function pine(x, y, s, k) {
    b(x, y - s, 1, s, k);
    for (let j = 3; j < s; j++) {
      let a = F(j * (0.05 + 0.14 * rand()));
      b(x - a, y - s + j, a * 2 + 1, 1, k);
    }
  }
  function water(y, x) {
    fade(y, h, ["#6e142a", night]);
    for (let i = 0; i < 3200; i++) {
      let a = I(w);
      b(
        a,
        y + I(h - y),
        1 + I(18),
        1,
        ab(a - x) < rand() * 53 ? "#ff546267" : "#07041178",
      );
    }
  }
  function shine(t, x, y) {
    for (let j = 0; j < 85; j++) {
      let a = j * 83.956;
      b(
        x + si(a) * 37 + 4 * si(2 * tau * t + a),
        y + F((h - y) * ((j * 7.325) % 1)),
        3 + (j % 10),
        1,
        "#ff96a05c",
      );
    }
  }
  function blink(t, x, y, n = 2) {
    let z = (1 + co(t * tau * n)) * 0.5;
    p.globalAlpha = 0.24 + 0.76 * z * z;
    beacon(x, y, 13);
    p.globalAlpha = 1;
  }
  function shelf(x, y, a, d) {
    b(x, y, a, d, black);
    b(x + 1, y, a - 2, 1, clay);
    b(x + 3, y + 2, a - 6, 1, wine);
    for (let i = 0; i < 5; i++)
      b(x + 4 + i * 4, y + 6, 2, 1, i == 0 ? light : clay);
  }
  function lamp(x, y, d) {
    b(x, y, d, 1, light);
    b(x + 1, y, d - 2, 1, snow);
    halo(x + d / 2, y, d, "#ff283b5e");
  }

  function scene(seed, init) {
    seedZ = seed;
    const field = canvas();
    p = field.getContext("2d");
    p.imageSmoothingEnabled = false;
    const action = init();
    noise(19700);
    p = view.getContext("2d");
    p.imageSmoothingEnabled = false;
    return (t, progress) => {
      p.drawImage(field, 0, 0);
      action(t, progress);
    };
  }
  // Pulse / hillside console
  if (name === "Pulse")
    return scene(1554, () => {
      sky(310, 65, 45, 148);
      peak(102, 30, "#83142e", 1);
      peak(121, 26, "#4d1021", 3, 1);
      peak(131, 20, deep, 5, 2);
      water(142, 310);
      for (let j = 0; j < 135; j++)
        b(I(w), 140 - I(5), 2, 1, rand() > 0.5 ? light : "#902331");
      for (let k of [0, 67, 249, 394]) {
        b(k, 0, 9, 169, black);
        b(k + 9, 0, 2, 162, clay);
        l(k, 12, k + 24, 0, black, 7);
      }
      b(0, 0, w, 10, black);
      b(0, 153, w, 12, black);
      b(0, 153, w, 2, clay);
      b(0, 156, w, 1, wine);
      for (let i = 0; i < 4; i++) {
        l(258, 7, 153 + 25 * i, 116, night, 3);
        l(255, 7, 151 + 25 * i, 115, wine);
      }
      b(0, 165, w, 82, "#180b12");
      for (let i = 0; i < 1350; i++)
        b(I(w), 165 + I(79), 2 + I(30), 1, "#ef345412");
      for (let i = 0; i < 3; i++) {
        shelf(-30, 110 + i * 28, 86, 26);
        for (let m = 0; m < 13; m++)
          b(2 + m * 4, 120 + i * 28, 2, 6, m % 3 ? wine : fire);
      }
      // CRT with stepped shell, vent slots, screen and base
      b(78, 175, 142, 21, black);
      b(54, 66, 183, 118, black);
      b(58, 62, 174, 126, black);
      b(62, 59, 166, 126, black);
      b(65, 58, 161, 1, light);
      b(61, 60, 168, 1, clay);
      b(232, 65, 3, 116, clay);
      b(236, 68, 1, 104, light);
      for (let j = 0; j < 17; j++) b(212, 78 + j * 3, 12, 1, wine);
      for (let y of [142, 163]) {
        dot(218, y, 8, wine);
        dot(218, y, 6, black);
        l(218, y, 222, y - 4, light);
      }
      b(64, 71, 140, 101, wine);
      b(66, 69, 135, 105, wine);
      b(66, 72, 136, 98, black);
      b(70, 76, 128, 90, "#280b16");
      halo(130, 120, 75, "#e8143933");
      for (let j = 77; j <= 166; j += 3) b(70, j, 128, 1, "#11061077");
      b(76, 82, 114, 1, clay);
      b(76, 88, 3, 3, light);
      // The original console label was baked into the field before DM Mono loaded.
      text("chief / mac", 84, 92, light, 8, "monospace");
      lamp(192, 179, 5);
      // keyboard
      for (let i = 0; i < 35; i++) {
        let k = F(i / 3);
        b(72 - k, 195 + i, 168 + k * 2, 1, i === 0 ? light : night);
        if (i % 7 < 5)
          for (let j = 0; j < 14; j++) {
            let e = F((168 + k * 2) / 14);
            b(75 - k + j * e, 196 + i, e - 2, 1, i % 7 === 0 ? clay : wine);
          }
      }
      b(106, 224, 90, 4, wine);
      // mug and handle, coil wire
      for (let j = 0; j < 3; j++) {
        ring(324, 170, 11 + j, black);
        ring(324, 170, 11 + j, wine, -1.44, 0.49);
      }
      b(284, 153, 40, 38, night);
      b(286, 191, 36, 2, night);
      b(284, 152, 40, 2, light);
      b(321, 154, 2, 34, clay);
      for (let j = 0; j < 21; j++)
        ring(249 + j * 5, 209 + 8 * si(j / 5), 7, black);
      for (let i = 0; i < 3; i++) shelf(373, 128 + i * 24, 62, 21);
      const idle = ["> pulse", "  linked to nas", "> run tests", "  24 passed"];
      const request = [
        "> pulse",
        "> request edit",
        "  waiting for",
        "  approval",
      ];
      return (t, progress) => {
        let u = t * tau;
        for (let i = 0; i < 3; i++)
          for (let j = 0; j < 28; j++) {
            p.globalAlpha = (1 - j / 28) * 0.55;
            b(297 + i * 6 + 3 * si(j * 0.29 + i - u * 3), 149 - j, 1, 1, warm);
          }
        p.globalAlpha = 1;
        let index = 0,
          cols = 0;
        const lines = progress === undefined ? idle : request;
        const typing = progress === undefined ? t : 0.12 + 0.88 * progress;
        lines.forEach((line, j) => {
          let n = Math.max(
            0,
            Math.min(line.length, F((typing - j * 0.213) * 88)),
          );
          text(line.slice(0, n), 78, 108 + j * 14, j % 2 ? light : snow, 10);
          if (typing >= j * 0.213) {
            index = j;
            cols = n;
          }
        });
        if (si(8 * u) > 0.0) b(79 + cols * 6, 109 + 14 * index, 6, 2, light);
        b(70, 77 + F(t * 87), 128, 2, "#ff496628");
        blink(t, 194, 179, 4);
        for (let i = 0; i < 35; i++)
          b(
            303 + si(i * 2.1 + u) * 6 + si(18 * i) * 42,
            143 + (i % 9),
            (i % 6) + 3,
            1,
            "#ff596250",
          );
      };
    });
  // Oxi / The lookout
  if (name === "Oxi")
    return scene(281, () => {
      sky(106, 77, 58, 154);
      peak(108, 32, "#ae233a", 1, 1);
      peak(124, 21, "#6e1428", 3, 4);
      peak(137, 17, "#390f1b", 6);
      water(149, 100);
      for (let i = 0; i < 95; i++)
        b(I(w), 148 - I(5), 1 + I(2), 1, rand() > 0.6 ? warm : clay);
      for (let x = 130; x < 416; x++) {
        let y = F(
          Math.max(156, 245 - (x - 130) * 0.67) + si(x * 0.19) * 2 + I(6),
        );
        b(x, y, 1, h, black);
        if (x % 3 == 0) pine(x, y, 4 + I(x < 245 ? 19 : 8), night);
      }
      // mountain fire lookout with glass walls, roof, cross braces, stairs
      for (let i of [236, 262, 308, 333]) {
        b(i, 110, 6, 70, black);
        b(i, 123, 1, 50, clay);
      }
      for (let x of [236, 278]) {
        l(x, 116, x + 54, 171, night, 4);
        l(x + 54, 116, x, 171, black, 4);
        l(x, 115, x + 54, 170, clay);
      }
      for (let i = 0; i < 16; i++) {
        b(194 + i * 3, 164 - i * 3, 5, 2, night);
        if (i % 4 === 0) b(194 + i * 3, 155 - i * 3, 1, 10, black);
      }
      l(194, 155, 241, 108, black, 2);
      l(193, 167, 240, 120, black, 2);
      b(209, 108, 148, 10, night);
      b(207, 108, 152, 1, light);
      b(210, 111, 148, 1, clay);
      b(223, 69, 119, 39, night);
      b(227, 77, 110, 22, fire);
      for (let x = 227; x < 337; x++) {
        b(
          x,
          77,
          1,
          22,
          "rgba(26,3,10," + ((x - 227) / 140 + 0.06 * si(x * 0.6)) + ")",
        );
      }
      for (let x = 227; x < 338; x += 11) {
        b(x, 77, 2, 23, night);
        b(x + 2, 77, 1, 22, "#ffce9538");
      }
      for (let x of [236, 268, 300, 333]) b(x, 74, 4, 28, black);
      for (let j = 0; j < 18; j++)
        b(225 + I(108), 92 + I(4), 2 + I(8), 6, night);
      b(218, 71, 130, 5, black);
      for (let j = 0; j < 13; j++)
        b(215 + 3 * j, 71 - j, 136 - 6 * j, 1, night);
      l(214, 71, 251, 58, warm);
      l(251, 58, 311, 58, light);
      for (let j of [254, 304, 316]) {
        b(j, j === 304 ? 16 : 39, 2, 20 + (j === 304 ? 26 : 0), black);
        l(j - 10, 45, j + 9, 45, black);
        l(j, 34, j + 14, 58, black);
      }
      b(300, 32, 10, 1, black);
      b(297, 26, 16, 1, black);
      b(304, 15, 1, 12, light);
      for (let x = 207; x <= 359; x += 8) b(x, 98, 1, 10, night);
      b(207, 98, 152, 1, night);
      b(207, 102, 152, 1, night);
      for (let i = 0; i < 95; i++) {
        let x = I(435);
        if (x < 86 || x > 330) pine(x, 246, 10 + I(x > 330 ? 102 : 53), black);
      }
      return (t, progress) => {
        shine(t, 100, 149);
        blink(t, 304, 15, 3);
        blink(t + 0.14, 254, 39, 2);
        // Sweep from the lookout to the far bank when the request is answered.
        const sweep = progress === undefined ? 0 : 1 - progress;
        let angle = 3.07 + 0.34 * si((t + sweep * sweep) * tau),
          x = 224,
          y = 83;
        p.save();
        p.beginPath();
        p.moveTo(x, y);
        p.lineTo(x + 310 * co(angle - 0.085), y + 310 * si(angle - 0.085));
        p.lineTo(x + 310 * co(angle + 0.085), y + 310 * si(angle + 0.085));
        p.closePath();
        let z = p.createRadialGradient(x, y, 0, x, y, 275);
        z.addColorStop(0, "#ffc4afaa");
        z.addColorStop(0.28, "#ff474d5e");
        z.addColorStop(1, "#ff133300");
        p.fillStyle = z;
        p.fill();
        p.restore();
        beacon(x, y, 22 + sweep * 36);
        for (let j = 0; j < 9; j++) {
          let xx = 229 + j * 11;
          p.globalAlpha = 0.36 + 0.28 * si(j - t * tau * 2);
          b(xx, 78, 7, 14, warm);
        }
        p.globalAlpha = 1;
        for (let j = 0; j < 3; j++) {
          let x = F(11 + j * 41),
            y = F(140 + 8 * si(x));
          blink(t + 0.08 * j, x, y, 2);
        }
      };
    });
  // Heme / the drive
  if (name === "Heme")
    return scene(341, () => {
      fade(0, h, [night, "#62152d", night]);
      let X = 208,
        Y = 119;
      for (let j = 0; j < 55; j++) {
        let x = I(w);
        b(x, 0, I(17) + 2, h, deep);
        b(x, 0, 1, h, wine);
        for (let n = 0; n < 6; n++) b(x, I(h), I(13) + 2, 4, black);
      }
      for (let side of [-1, 1]) {
        let x = (a) => X + side * a;
        for (let j = 0; j < 5; j++) {
          let a = x(105 + j * 18);
          b(a - 8, 0, 16, h, black);
          b(a - 6, 0, 1, h, clay);
          b(a - 4, 0, 2, h, wine);
          for (let i = 0; i < 6; i++) {
            b(a - 9, 21 + i * 39, 18, 8, deep);
            b(a - 9, 21 + i * 39, 18, 1, clay);
          }
        }
        for (let j = 0; j < 3; j++) {
          let y = 72 + j * 48;
          b(x(148) - 84, y - 14, 168, 28, night);
          b(x(148) - 84, y - 13, 168, 1, clay);
          b(x(148) - 84, y + 10, 168, 1, wine);
          b(x(148) - 84, y - 3, 168, 7, "#790c23");
          b(x(148) - 84, y - 1, 168, 2, fire);
          for (let i of [103, 152, 161, 193]) {
            b(x(i) - 3, y - 16, 8, 32, black);
            b(x(i) - 3, y - 16, 1, 32, clay);
            b(x(i) - 2, y - 16, 5, 2, wine);
          }
        }
        for (let j of [0, 1]) {
          let y = j ? 214 : 7;
          shelf(x(153) - 41, y, 82, 23);
          for (let i = 0; i < 16; i++)
            b(x(153) - 33 + 4 * i, y + 11, 2, 6, rand() < 0.5 ? clay : fire);
        }
      }
      for (let i = 0; i < 5; i++) {
        let xx = X - 35 + i * 17;
        b(xx, 0, 13, h, night);
        b(xx + 2, 0, 2, h, clay);
      }
      for (let [d, col] of [
        [110, night],
        [105, wine],
        [102, black],
        [94, "#601225"],
        [92, deep],
        [82, night],
        [78, fire],
        [76, "#2c0b19"],
        [59, black],
        [50, wine],
        [45, night],
        [39, "#76162b"],
        [36, deep],
      ])
        dot(X, Y, d, col);
      for (let i = 0; i < 84; i++) {
        let a = (tau * i) / 84,
          u = co(a),
          v = si(a);
        l(
          X + u * 97,
          Y + v * 97,
          X + u * 102,
          Y + v * 102,
          i % 7 == 0 ? light : clay,
          2,
        );
        if (i % 7 == 0) {
          dot(X + u * 87, Y + v * 87, 4, black);
          dot(X + u * 87, Y + v * 87, 2, clay);
          b(X + u * 87, Y + v * 87, 1, 1, warm);
        }
      }
      for (let j = 0; j < 14; j++)
        ring(
          X,
          Y,
          95,
          j % 3 ? fire : warm,
          (tau * j) / 14,
          (tau * (j + 0.55)) / 14,
        );
      return (t, progress) => {
        // Add one turn, easing back into the original rotation.
        const extra =
          progress === undefined ? 0 : tau * progress - si(tau * progress);
        let q = t * tau + extra,
          pulse = pw(0.5 + 0.5 * co(4 * q), 4);
        for (let j = 0; j < 16; j++) {
          let a = q * 0.5 + (j * tau) / 16;
          for (let i = 0; i < 14; i++) {
            let z = a + 0.009 * i;
            ring(
              X,
              Y,
              61 + i,
              i == 0 ? warm : i < 3 ? light : i == 13 ? clay : night,
              z,
              z + 0.29,
            );
          }
        }
        for (let j = 0; j < 6; j++) {
          let a = (j * tau) / 6 - q;
          ring(X, Y, 47, light, a, a + 0.7, 2);
          ring(X, Y, 53, clay, a + 0.3, a + 0.86, 2);
        }
        halo(X, Y, 79 + 40 * pulse, "#ff152a88");
        dot(X, Y, 30 + rn(pulse * 3), fire);
        ring(X, Y, 33, warm);
        for (let i = 0; i < 6; i++) {
          ring(
            X,
            Y,
            28 - 3 * i,
            i % 2 ? "#ff6573" : warm,
            i + q,
            i + q + 3.6,
            2,
          );
        }
        dot(X, Y, 14 + rn(pulse * 7), warm);
        dot(X, Y, 8 + rn(pulse * 9), snow);
        for (let j = 0; j < 3; j++)
          for (let side of [-1, 1]) {
            let z = (4 * t + j / 3) % 1,
              dx = j === 1 ? z : 1 - z;
            let xx = X + side * (110 + dx * 111),
              y = 72 + j * 48;
            for (let i = 0; i < 15; i++) {
              let xx2 = xx + side * i * (j === 1 ? -1 : 1);
              if (
                ab(xx2 - X) > 108 &&
                ![103, 152, 161, 193].some((a) => ab(ab(xx2 - X) - a) < 4)
              )
                b(xx2, y - 2, 1, 4, i < 6 ? snow : light);
            }
            halo(xx, y, 16);
          }
      };
    });
  // memd / the archive, one-point perspective
  if (name === "memd")
    return scene(1398, () => {
      let x0 = 208,
        y0 = 111,
        led = [];
      fade(0, h, [black, "#690f24", night]);
      halo(x0, y0, 115, "#ff1937ab");
      for (let i = 0; i < 8; i++) {
        let d = 16 * 1.51 ** i;
        b(x0 - d, y0 - d * 0.64, 2 * d, 4, night);
        b(x0 - d, y0 + d * 0.6, 2 * d, 2, clay);
      }
      for (let i = -6; i <= 6; i++) {
        l(x0, y0, x0 + i * 44, 243, "#a42339");
        l(x0, y0, x0 + i * 48, 0, "#500c1f", 2);
      }
      for (let i = 0; i < 3400; i++)
        b(I(w), 122 + I(130), I(10) + 1, 1, "#07060e75");
      for (let j = 0; j < 5; j++) {
        let d = 12 * 1.65 ** j;
        lamp(x0 - d * 0.27, y0 - d, d * 0.54);
      }
      b(190, 83, 36, 50, deep);
      b(193, 86, 30, 46, fire);
      b(195, 88, 26, 44, black);
      b(207, 88, 1, 44, clay);
      lamp(199, 80, 18);
      for (let side of [-1, 1])
        for (let j = 0; j < 8; j++) {
          let d = 21 * 1.365 ** j,
            e = d * 1.32;
          for (let a = F(d); a <= e + 4; a++) {
            let x = x0 + side * a,
              y = y0 - 0.811 * a,
              k = 1.58 * a;
            b(x, y - 13, 1, k + 22, black);
            b(x, y - 2, 1, k + 4, wine);
            b(x, y, 1, k, night);
            b(x, y + k + 4, 1, 2, fire);
            if (a > e) continue;
            for (let m = 0; m < 13; m++) {
              let yy = y + (m * k) / 13;
              b(x, yy, 1, k / 13 - 1, m % 3 ? deep : "#290e1a");
              b(x, yy, 1, 1, clay);
              if (a > d * 1.03 && a < d * 1.18)
                b(x, yy + k * 0.028, 1, 1, m % 2 ? clay : wine);
              if (a > e - 0.05 * d)
                b(x, yy + 2, 1, 2, m % 5 === 0 ? light : clay);
              if (a === F(d) + 2)
                led.push([
                  x,
                  y0 - 0.811 * a + ((m + 0.5) * k) / 13,
                  rand(),
                  Math.max(1, F(d * 0.035)),
                ]);
            }
          }
          let x = x0 + side * d;
          b(x - 1, y0 - d * 0.811 - 6, 3, 1.6 * d + 11, black);
          b(x, y0 - d * 0.811, 1, d * 1.55, clay);
          b(x, y0 - d * 0.811, 1, d * 0.24, light);
        }
      for (let j = 0; j < 100; j++) {
        let x = 188 + I(42),
          y = 133 + I(111);
        b(x, y, 1 + I(5), 1, "#fa273e45");
      }
      return (t, progress) => {
        for (let [x, y, r, s] of led) {
          let z = si((2 * t + r) * tau);
          if (z > 0.41) {
            b(x, y, s, s * 0.7, z > 0.93 ? warm : fire);
            if (z > 0.985) halo(x, y, 8);
          }
        }
        let v = 0.5 - 0.5 * co(t * tau),
          d = 23 + 180 * v,
          yy = 111 + (v - 0.45) * d;
        for (let side of [-1, 1]) {
          let x = 208 + side * d;
          halo(x, yy, 42, "#f20b2f8c");
          b(x, yy, side * F(d * 0.16), 1 + F(d * 0.028), snow);
          b(x, 111 + 0.8 * d, side * F(d * 0.16), 2, warm);
        }
        for (let j = 0; j < 9; j++) {
          let z = (t * 2 + j / 9) % 1,
            dx = 9 + 114 * z ** 2;
          p.globalAlpha = (1 - z) ** 1.8;
          b(208 - dx * 0.62, 126 + dx, dx * 1.24, 1, light);
        }
        p.globalAlpha = 1;
        if (progress !== undefined) {
          const depth = 182 - 161 * progress;
          for (const side of [-1, 1]) {
            const x = 208 + side * depth;
            b(x, 111 - depth * 0.81, 2, depth * 1.55, warm);
            halo(x, 111, 38);
          }
          if (progress === 1) halo(208, 106, 36);
        }
        blink(t, 208, 81, 2);
      };
    });
  // Wire / crossing the river
  if (name === "Wire")
    return scene(749, () => {
      sky(225, 93, 68, 164);
      peak(131, 19, "#a61932", 1);
      peak(146, 18, "#631325", 2, 1);
      peak(163, 16, "#2c0c1a", 3, 2);
      water(167, 220);
      for (let j = 0; j < 148; j++) {
        let x = I(w);
        b(x, 166 - I(4), 1 + I(2), 1, rand() < 0.4 ? warm : fire);
      }
      for (let i = 0; i < 157; i++) {
        let x = I(w);
        if (x < 128 || x > 291) {
          let s = I(18) + ab(x - 208) * 0.28;
          pine(x, 257, s, night);
        }
      }
      const towers = [
          [-18, 22],
          [75, 46],
          [159, 94],
          [270, 103],
          [368, 28],
          [441, 8],
        ],
        wires = [];
      function cable(i, j, t) {
        let [x1, y1] = towers[i],
          [x2, y2] = towers[i + 1];
        return [
          x1 + (x2 - x1) * t,
          y1 +
            (y2 - y1) * t +
            4 * t * (1 - t) * (0.22 * (x2 - x1) + j * 1.7) +
            j * (15 - 0.05 * (y1 + (y2 - y1) * t)),
        ];
      }
      for (let i = 0; i < towers.length - 1; i++)
        for (let j = 0; j < 4; j++)
          for (let n = 0; n < 200; n++) {
            let [x, y] = cable(i, j, n / 200);
            b(x, y, 1, j === 1 ? 3 : 1, black);
            if (j === 1) b(x, y - 1, 1, 1, clay);
          }
      for (let [x, y] of towers) {
        let ht = y > 70 ? 105 : 226;
        for (let side of [-1, 1])
          for (let j = 0; j < 9; j++) {
            let z = j / 9,
              u = 3 + z * z * ht * 0.1,
              f = 3 + (z + 1 / 9) ** 2 * ht * 0.1,
              yy = y - 10 + z * ht;
            l(x + side * u, yy, x + side * f, yy + ht / 9, black, 2);
            l(x + side * u, yy, x - side * f, yy + ht / 9, black);
            l(x - u, yy, x + u, yy, night);
          }
        for (let j = 0; j < 4; j++) {
          let yy = y + j * (15 - 0.05 * y);
          b(x - 12, yy, 25, 2, black);
          b(x - 10, yy - 3, 2, 3, night);
          b(x + 10, yy - 3, 2, 3, night);
          l(x - 10, yy + 1, x, yy + 6, black);
          l(x + 10, yy + 1, x, yy + 6, black);
        }
        b(x - 1, y - 15, 3, 10, black);
        b(x - 8, y - 12 + ht, 16, 11, night);
      }
      for (let i = 0; i < 105; i++) {
        let x = I(w);
        if (x < 125 || x > 300)
          pine(x, 251, 12 + I(35) + ab(x - 208) * 0.18, black);
      }
      return (t, progress) => {
        shine(t, 218, 167);
        // Send the demo signal over the second cable between the visible towers.
        if (progress !== undefined) {
          const position = 1 + progress * 3;
          const segment = Math.floor(position);
          const [x, y] = cable(segment, 1, position - segment);
          halo(x, y, 42);
          dot(x, y, 4, snow);
          ring(x, y, 8, warm);
        }
        for (let [x, y] of towers) blink(t + x / 460, x, y - 15, 3);
        for (let j of [0, 1, 3]) {
          let speed = j === 1 ? 2 : 1;
          for (let k = 0; k < 48; k++) {
            let z = (t * speed + j * 0.24 - k * 0.002 + 2) % 1;
            if (j === 3) z = 1 - z;
            let i = Math.min(4, F(z * 5));
            let [x, y] = cable(i, j, z * 5 - i);
            p.globalAlpha = (1 - k / 48) ** 1.6;
            if (!k) {
              halo(x, y, 21, "#ff1946dd");
              dot(x, y, 2, snow);
            }
            b(x, y, 2, 2, light);
            b(x, y, 2, 1, warm);
          }
          p.globalAlpha = 1;
        }
      };
    });
  throw new Error("Unknown Highlands scene");
}
