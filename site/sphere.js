/* ==========================================================================
 * NEON SYSTEMS // "Powered by the oxabl-project"
 * The oxabl engine sphere: seven nested bands (three shells) turning around a glowing `o`.
 * A small Canvas 2D port of the renderer on oxabl.org (MIT), tinted to this page: no crate labels,
 * sky, hover or drag. Zero dependencies.
 *
 * Cost control: app.js adds this script only when the section is within 150 px of the viewport, so a
 * visit that never scrolls there never downloads it. The loop runs only while the section is on
 * screen and the tab is visible, the device pixel ratio is capped at 2, frames are capped at about
 * 30 per second, and a governor drops to 1x and then to a still frame on a slow machine. Under
 * prefers-reduced-motion the sphere is one still frame; without JavaScript it is a WebP in
 * <noscript>. The box is a fixed 160 px square, so drawing never moves the layout.
 * The WebP is that still frame at 2x on a transparent background (reduced-motion screenshot of
 * .oxabl-sphere, `magick -quality 72 -define webp:alpha-quality=80 -define webp:method=6`), named
 * with `sha256sum | cut -c1-8`; redo it when the palette or the geometry here changes, then run
 * `node site/check-assets.mjs`.
 * ========================================================================== */
(function () {
  'use strict';

  var section = document.querySelector('.oxabl-section');
  var box = section && section.querySelector('.oxabl-sphere');
  var canvas = box && box.querySelector('.oxabl-canvas');
  var coronaCanvases = box ? box.querySelectorAll('.oxabl-corona') : [];
  if (!canvas || !window.IntersectionObserver || !window.Path2D) return;
  var ctx = null; // created on the first approach, so nothing but the observer costs time at load

  /* ---- Geometry (the oxabl engine model) ---- */

  var TAU = Math.PI * 2;
  var SIZE = 160; // CSS px, same as .oxabl-sphere
  var RADIUS_PX = 58;
  var PERSPECTIVE = 0.17;
  var INNER = 0.44;
  var STAR_SIZE = 0.255;
  var CORONA_SIZE = 1.38;
  var STEPS = 64;
  var POINT_COUNT = STEPS + 1;
  var CHUNK = 2;
  var TIE_EVERY = 4;
  var PIECES_PER_BAND = STEPS / CHUNK;
  var LIGHT_LEVELS = 16;
  var LIGHT = 0.78;
  var RIM_REACH = 0.64;
  var DRIFT = 0.036;
  var START_YAW = 0.5;
  var START_PITCH = -0.3;
  var STILL_S = 4; // the time shown by the still frame and by the first animated frame
  var FRAME_MS_MIN = 30;

  // The favicon's `o`, in a 1000-unit box.
  var O_PATH =
    'M500 839.29Q390.5 839.29 313.9 828.23Q237.3 817.16 190.21 782.84Q143.12 748.51 121.56 679.86Q100 611.21 100 496.6Q100 385.39 121.56 318.44Q143.12 251.49 190.21 217.45Q237.3 183.4 313.9 172.06Q390.5 160.71 500 160.71Q610.07 160.71 686.38 172.06Q762.7 183.4 809.79 217.45Q856.88 251.49 878.44 318.44Q900 385.39 900 496.6Q900 611.21 878.44 679.86Q856.88 748.51 809.79 782.84Q762.7 817.16 686.38 828.23Q610.07 839.29 500 839.29ZM791.06 496.6Q791.06 415.46 782.84 366.67Q774.61 317.87 746.81 293.19Q719.01 268.51 660.28 260Q601.56 251.49 500 251.49Q399.01 251.49 340 260Q280.99 268.51 253.19 293.19Q225.39 317.87 217.16 366.67Q208.94 415.46 208.94 496.6Q208.94 580.57 217.16 631.06Q225.39 681.56 253.19 706.81Q280.99 732.06 340 740.28Q399.01 748.51 500 748.51Q601.56 748.51 660.28 740.28Q719.01 732.06 746.81 706.81Q774.61 681.56 782.84 631.06Q791.06 580.57 791.06 496.6Z';

  // Inner containment trusses, middle collector arrays, outer telemetry rings.
  var SHELLS = [
    { width: 0.108, spin: 0.145, axis: [0.3, 1, 0.2], truss: true, bands: [[0.2, 1, 0.3], [1, -0.2, 0.4]] },
    { width: 0.078, spin: -0.095, axis: [-0.4, 1, 0.5], truss: false, bands: [[-0.6, 0.5, 1], [0.7, 0.8, -0.3]] },
    { width: 0.056, spin: 0.058, axis: [0.2, 1, -0.3], truss: false, bands: [[0, 1, -0.15], [1, 0.3, 0.6], [-0.5, 0.4, -1]] }
  ];

  function normalize(v) {
    var len = Math.hypot(v[0], v[1], v[2]);
    return [v[0] / len, v[1] / len, v[2] / len];
  }

  function cross(a, b) {
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  }

  var BAND_COUNT = 0;
  SHELLS.forEach(function (shell) { BAND_COUNT += shell.bands.length; });
  var PIECE_COUNT = BAND_COUNT * PIECES_PER_BAND;

  var bandShell = new Uint8Array(BAND_COUNT);
  var bandRadius = new Float64Array(BAND_COUNT);
  var bandWidth = new Float64Array(BAND_COUNT);
  var bandFrame = new Float64Array(BAND_COUNT * 9); // u, v, normal per band
  var shellAxis = new Float64Array(SHELLS.length * 3);
  var pieceSeam = new Uint8Array(PIECE_COUNT);
  var pieceTie = new Uint8Array(PIECE_COUNT);

  (function buildBands() {
    var band = 0;
    SHELLS.forEach(function (shell, s) {
      shellAxis.set(normalize(shell.axis), s * 3);
      shell.bands.forEach(function (raw) {
        var normal = normalize(raw);
        var u = normalize(cross(normal, Math.abs(normal[1]) < 0.9 ? [0, 1, 0] : [1, 0, 0]));
        var v = cross(normal, u);
        bandShell[band] = s;
        bandRadius[band] = INNER + (band * (1 - INNER)) / (BAND_COUNT - 1);
        bandWidth[band] = shell.width;
        bandFrame.set(u, band * 9);
        bandFrame.set(v, band * 9 + 3);
        bandFrame.set(normal, band * 9 + 6);
        for (var i = 0; i < PIECES_PER_BAND; i += 1) {
          var piece = band * PIECES_PER_BAND + i;
          pieceTie[piece] = (i * CHUNK) % TIE_EVERY === 0 ? 1 : 0;
          // Module bulkheads at uneven spacing, a stand-in for the crate boundaries of the original.
          pieceSeam[piece] = ((Math.imul(i + 1, 2654435761) + band * 40503) >>> 0) % 100 < 20 ? 1 : 0;
        }
        band += 1;
      });
    });
  })();

  var stepCos = new Float64Array(POINT_COUNT);
  var stepSin = new Float64Array(POINT_COUNT);
  for (var k = 0; k < POINT_COUNT; k += 1) {
    stepCos[k] = Math.cos((k / STEPS) * TAU);
    stepSin[k] = Math.sin((k / STEPS) * TAU);
  }

  /* ---- Palette: the page's neon tubes on obsidian ---- */

  var PAPER = [14, 16, 21];
  var RULE = [24, 62, 68];
  var STRONG = [40, 128, 138];
  var MARK = [0, 245, 255];
  var CORONA_A = [0, 245, 255];
  var CORONA_B = [255, 30, 86];
  var INK = 'rgb(217, 253, 255)';
  var CORE = 'rgb(236, 254, 255)';

  function rgba(c, a) {
    return 'rgba(' + c[0] + ', ' + c[1] + ', ' + c[2] + ', ' + Math.max(0, Math.min(1, a)) + ')';
  }

  function mix(base, tint, a) {
    var t = Math.max(0, Math.min(1, a));
    return 'rgb(' + Math.round(base[0] + (tint[0] - base[0]) * t) + ', ' +
      Math.round(base[1] + (tint[1] - base[1]) * t) + ', ' +
      Math.round(base[2] + (tint[2] - base[2]) * t) + ')';
  }

  var PAPER_CSS = mix(PAPER, PAPER, 0);
  var lightFill = [];
  var nearGlow = [];
  var farGlow = [];
  for (var level = 0; level < LIGHT_LEVELS; level += 1) {
    var a = level / (LIGHT_LEVELS - 1);
    lightFill[level] = mix(PAPER, MARK, a * 0.62);
    nearGlow[level] = mix(STRONG, MARK, a);
    farGlow[level] = mix(RULE, MARK, a);
  }
  var NEAR_PLAIN = mix(STRONG, STRONG, 0);
  var FAR_PLAIN = mix(RULE, RULE, 0);

  function lightLevel(alpha) {
    return Math.round(Math.max(0, Math.min(1, alpha)) * (LIGHT_LEVELS - 1));
  }

  /* ---- Per-frame buffers (allocated once) ---- */

  var pointX = new Float32Array(BAND_COUNT * 2 * POINT_COUNT);
  var pointY = new Float32Array(BAND_COUNT * 2 * POINT_COUNT);
  var pointZ = new Float32Array(BAND_COUNT * 2 * POINT_COUNT);
  var viewFrame = new Float64Array(BAND_COUNT * 9);
  var pieceZ = new Float32Array(PIECE_COUNT);
  var pieceLight = new Float32Array(PIECE_COUNT);
  var pieceRim = new Float32Array(PIECE_COUNT);
  var pieceFill = new Uint8Array(PIECE_COUNT);
  var pieceStroke = new Uint8Array(PIECE_COUNT);

  var ratio = 1;
  var star = null;
  var oPath = null;

  function turnFrame(slot, shell, spinCos, spinSin, cosY, sinY, cosP, sinP) {
    var x = bandFrame[slot];
    var y = bandFrame[slot + 1];
    var z = bandFrame[slot + 2];
    var ax = shellAxis[shell * 3];
    var ay = shellAxis[shell * 3 + 1];
    var az = shellAxis[shell * 3 + 2];
    var d = (ax * x + ay * y + az * z) * (1 - spinCos);
    var tx = x * spinCos + (ay * z - az * y) * spinSin + ax * d;
    var ty = y * spinCos + (az * x - ax * z) * spinSin + ay * d;
    var tz = z * spinCos + (ax * y - ay * x) * spinSin + az * d;
    var x1 = tx * cosY + tz * sinY;
    var z1 = -tx * sinY + tz * cosY;
    viewFrame[slot] = x1;
    viewFrame[slot + 1] = ty * cosP - z1 * sinP;
    viewFrame[slot + 2] = ty * sinP + z1 * cosP;
  }

  // Projects the two edges of one band and scores each piece's lighting (the core lights the
  // inner face of the far half and the rim of the near half).
  function projectBand(band, clock, cosY, sinY, cosP, sinP) {
    var shell = bandShell[band];
    var spin = clock * SHELLS[shell].spin;
    var sCos = Math.cos(spin);
    var sSin = Math.sin(spin);
    var f = band * 9;
    turnFrame(f, shell, sCos, sSin, cosY, sinY, cosP, sinP);
    turnFrame(f + 3, shell, sCos, sSin, cosY, sinY, cosP, sinP);
    turnFrame(f + 6, shell, sCos, sSin, cosY, sinY, cosP, sinP);

    var r = bandRadius[band];
    var ux = viewFrame[f] * r;
    var uy = viewFrame[f + 1] * r;
    var uz = viewFrame[f + 2] * r;
    var vx = viewFrame[f + 3] * r;
    var vy = viewFrame[f + 4] * r;
    var vz = viewFrame[f + 5] * r;
    var hw = bandWidth[band] * r;
    var nx = viewFrame[f + 6] * hw;
    var ny = viewFrame[f + 7] * hw;
    var nz = viewFrame[f + 8] * hw;
    var cx = SIZE / 2;
    var cy = SIZE / 2;
    var sideA = band * 2 * POINT_COUNT;
    var sideB = sideA + POINT_COUNT;

    for (var step = 0; step < STEPS; step += 1) {
      var c = stepCos[step];
      var s = stepSin[step];
      var bx = ux * c + vx * s;
      var by = uy * c + vy * s;
      var bz = uz * c + vz * s;
      var az = bz + nz;
      var scaleA = RADIUS_PX / (1 - az * PERSPECTIVE);
      pointX[sideA + step] = cx + (bx + nx) * scaleA;
      pointY[sideA + step] = cy - (by + ny) * scaleA;
      pointZ[sideA + step] = az;
      var bzb = bz - nz;
      var scaleB = RADIUS_PX / (1 - bzb * PERSPECTIVE);
      pointX[sideB + step] = cx + (bx - nx) * scaleB;
      pointY[sideB + step] = cy - (by - ny) * scaleB;
      pointZ[sideB + step] = bzb;
    }
    pointX[sideA + STEPS] = pointX[sideA];
    pointY[sideA + STEPS] = pointY[sideA];
    pointZ[sideA + STEPS] = pointZ[sideA];
    pointX[sideB + STEPS] = pointX[sideB];
    pointY[sideB + STEPS] = pointY[sideB];
    pointZ[sideB + STEPS] = pointZ[sideB];

    var falloff = Math.pow(INNER / r, 1.5);
    var reach = RADIUS_PX * RIM_REACH;
    var reachSq = reach * reach;
    for (var index = 0; index < PIECES_PER_BAND; index += 1) {
      var piece = band * PIECES_PER_BAND + index;
      var start = sideA + index * CHUNK;
      var mid = start + 1;
      var z = (pointZ[start] + pointZ[start + CHUNK]) * 0.5;
      var facing = Math.max(-1, Math.min(1, z / r));
      pieceZ[piece] = z;
      pieceLight[piece] = facing < 0 ? -facing * falloff : 0;
      pieceRim[piece] = 0;
      if (facing > 0) {
        var dx = (pointX[mid] + pointX[mid + POINT_COUNT]) * 0.5 - cx;
        var dy = (pointY[mid] + pointY[mid + POINT_COUNT]) * 0.5 - cy;
        var dSq = dx * dx + dy * dy;
        if (dSq < reachSq) {
          var t = 1 - Math.sqrt(dSq) / reach;
          pieceRim[piece] = t * t * falloff;
        }
      }
    }
  }

  // Draws the pieces of one band on one side of the core: fills first, then edges, then bulkheads.
  // Neighbouring pieces with the same colour share one path, which also avoids hairline seams.
  function drawHalf(band, near) {
    var first = band * PIECES_PER_BAND;
    var code = -1;
    var open = false;
    var i;
    var piece;
    var a;
    var b;
    for (i = 0; i < PIECES_PER_BAND; i += 1) {
      piece = first + i;
      if ((pieceZ[piece] >= 0) !== near) continue;
      if (pieceFill[piece] !== code) {
        if (open) ctx.fill();
        code = pieceFill[piece];
        ctx.fillStyle = code === 0 ? PAPER_CSS : lightFill[code - 1];
        ctx.beginPath();
        open = true;
      }
      a = band * 2 * POINT_COUNT + i * CHUNK;
      b = a + POINT_COUNT;
      ctx.moveTo(pointX[a], pointY[a]);
      ctx.lineTo(pointX[a + 1], pointY[a + 1]);
      ctx.lineTo(pointX[a + 2], pointY[a + 2]);
      ctx.lineTo(pointX[b + 2], pointY[b + 2]);
      ctx.lineTo(pointX[b + 1], pointY[b + 1]);
      ctx.lineTo(pointX[b], pointY[b]);
      ctx.closePath();
    }
    if (open) ctx.fill();

    var truss = SHELLS[bandShell[band]].truss;
    var glow = near ? nearGlow : farGlow;
    code = -1;
    open = false;
    for (i = 0; i < PIECES_PER_BAND; i += 1) {
      piece = first + i;
      if ((pieceZ[piece] >= 0) !== near) continue;
      if (pieceStroke[piece] !== code) {
        if (open) ctx.stroke();
        code = pieceStroke[piece];
        ctx.strokeStyle = code === 0 ? (near ? NEAR_PLAIN : FAR_PLAIN) : glow[code - 1];
        ctx.beginPath();
        open = true;
      }
      a = band * 2 * POINT_COUNT + i * CHUNK;
      b = a + POINT_COUNT;
      ctx.moveTo(pointX[a], pointY[a]);
      ctx.lineTo(pointX[a + 1], pointY[a + 1]);
      ctx.lineTo(pointX[a + 2], pointY[a + 2]);
      ctx.moveTo(pointX[b], pointY[b]);
      ctx.lineTo(pointX[b + 1], pointY[b + 1]);
      ctx.lineTo(pointX[b + 2], pointY[b + 2]);
      if (pieceTie[piece] === 1 && pieceSeam[piece] === 0) {
        ctx.moveTo(pointX[a], pointY[a]);
        ctx.lineTo(pointX[b], pointY[b]);
        if (truss) {
          ctx.moveTo(pointX[a], pointY[a]);
          ctx.lineTo(pointX[b + CHUNK], pointY[b + CHUNK]);
        }
      }
    }
    if (open) ctx.stroke();

    ctx.lineWidth = 1.4;
    ctx.strokeStyle = near ? INK : NEAR_PLAIN;
    ctx.beginPath();
    for (i = 0; i < PIECES_PER_BAND; i += 1) {
      piece = first + i;
      if ((pieceZ[piece] >= 0) !== near || pieceSeam[piece] !== 1) continue;
      a = band * 2 * POINT_COUNT + i * CHUNK;
      ctx.moveTo(pointX[a], pointY[a]);
      ctx.lineTo(pointX[a + POINT_COUNT], pointY[a + POINT_COUNT]);
    }
    ctx.stroke();
    ctx.lineWidth = 1;
  }

  /* ---- Baked sprites ---- */

  // The glowing `o` core with its containment ring, drawn once per pixel ratio.
  function buildStar() {
    if (!oPath) oPath = new Path2D(O_PATH);
    var size = RADIUS_PX * STAR_SIZE * 1.15;
    var reach = size * 1.18;
    var sheet = document.createElement('canvas');
    sheet.width = sheet.height = Math.ceil(reach * 2 * ratio);
    var g = sheet.getContext('2d');
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    var discR = size * 0.54;
    var bloom = g.createRadialGradient(reach, reach, discR * 0.1, reach, reach, reach);
    bloom.addColorStop(0, 'rgba(220, 255, 255, 0.85)');
    bloom.addColorStop(0.35, rgba(MARK, 0.62));
    bloom.addColorStop(0.68, rgba(MARK, 0.2));
    bloom.addColorStop(1, rgba(MARK, 0));
    g.fillStyle = bloom;
    g.fillRect(0, 0, reach * 2, reach * 2);
    g.strokeStyle = rgba(MARK, 0.55);
    g.lineWidth = 1.2;
    g.beginPath();
    g.arc(reach, reach, discR * 0.92, 0, TAU);
    g.stroke();
    var oSize = size * 0.82;
    g.translate(reach - oSize / 2, reach - oSize / 2);
    g.scale(oSize / 1000, oSize / 1000);
    g.shadowColor = rgba(MARK, 0.98);
    g.shadowBlur = size * 0.28 * ratio;
    g.fillStyle = CORE;
    g.fill(oPath);
    star = { sheet: sheet, reach: reach };
  }

  // Two blurred plume sheets, rotated by CSS in opposite directions. Baked once at 80 px.
  function buildCorona() {
    var els = coronaCanvases;
    for (var n = 0; n < els.length; n += 1) {
      var el = els[n];
      var tint = n === 0 ? CORONA_A : CORONA_B;
      var seed = n === 0 ? 0.4 : 2.7;
      var size = el.width;
      var g = el.getContext('2d');
      var c = size / 2;
      g.clearRect(0, 0, size, size);
      g.save();
      g.filter = 'blur(' + Math.max(3, Math.round(size * 0.045)) + 'px)';
      var lobes = 18;
      var maxStr = n === 0 ? 0.34 : 0.26;
      for (var i = 0; i < lobes; i += 1) {
        var ang = (i / lobes) * TAU + seed * 0.3;
        var w = plumeWeight(ang, seed);
        if (w < 0.12) continue;
        var len = c * (0.46 + w * 0.44);
        var spread = 0.22 + w * 0.26;
        var grad = g.createRadialGradient(c, c, c * 0.06, c, c, len);
        grad.addColorStop(0, rgba(tint, w * maxStr));
        grad.addColorStop(0.5, rgba(tint, w * maxStr * 0.38));
        grad.addColorStop(1, rgba(tint, 0));
        g.fillStyle = grad;
        g.beginPath();
        g.moveTo(c, c);
        g.arc(c, c, len, ang - spread, ang + spread);
        g.closePath();
        g.fill();
      }
      g.restore();
      if (n === 0) {
        var halo = g.createRadialGradient(c, c, 0, c, c, c);
        halo.addColorStop(0, rgba(MARK, 0.58));
        halo.addColorStop(0.16, rgba(MARK, 0.4));
        halo.addColorStop(0.42, rgba(MARK, 0.13));
        halo.addColorStop(0.75, rgba(MARK, 0.03));
        halo.addColorStop(1, rgba(MARK, 0));
        g.fillStyle = halo;
        g.fillRect(0, 0, size, size);
      }
    }
  }

  // Smooth seeded noise, so the plumes are not regular cones.
  function plumeWeight(angle, seed) {
    var a = angle + seed;
    var w1 = 0.5 + 0.5 * Math.sin(a * 3 + Math.sin(a * 2 + seed) * 1.1);
    var w2 = 0.5 + 0.5 * Math.sin(a * 5 - Math.cos(a * 3 - seed * 0.7) * 0.9);
    var w3 = 0.5 + 0.5 * Math.sin(a * 9 + Math.sin(a * 4 + seed * 1.9) * 0.8);
    return Math.pow(w1 * 0.45 + w2 * 0.35 + w3 * 0.2, 1.55);
  }

  /* ---- One frame ---- */

  function resizeCanvas() {
    canvas.width = Math.round(SIZE * ratio);
    canvas.height = Math.round(SIZE * ratio);
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    star = null;
  }

  function draw(timeS) {
    if (!star) buildStar();
    var yaw = START_YAW + DRIFT * timeS;
    var cosY = Math.cos(yaw);
    var sinY = Math.sin(yaw);
    var cosP = Math.cos(START_PITCH);
    var sinP = Math.sin(START_PITCH);
    var pulse = 1 + 0.075 * Math.sin(timeS * 1.35) + 0.035 * Math.sin(timeS * 3.15);

    var band;
    for (band = 0; band < BAND_COUNT; band += 1) {
      projectBand(band, timeS, cosY, sinY, cosP, sinP);
    }
    for (var piece = 0; piece < PIECE_COUNT; piece += 1) {
      var light = pieceLight[piece];
      pieceFill[piece] = light > 0.02 ? 1 + lightLevel(light * LIGHT * pulse) : 0;
      var glow = (light + pieceRim[piece]) * pulse;
      pieceStroke[piece] = glow > 0.03 ? 1 + lightLevel(glow) : 0;
    }

    ctx.clearRect(0, 0, SIZE, SIZE);
    ctx.lineWidth = 1;
    for (band = BAND_COUNT - 1; band >= 0; band -= 1) drawHalf(band, false);
    ctx.globalAlpha = Math.min(1, pulse);
    ctx.drawImage(star.sheet, SIZE / 2 - star.reach, SIZE / 2 - star.reach, star.reach * 2, star.reach * 2);
    ctx.globalAlpha = 1;
    for (band = 0; band < BAND_COUNT; band += 1) drawHalf(band, true);
  }

  /* ---- Loop: only while visible ---- */

  var reduced = matchMedia('(prefers-reduced-motion: reduce)');
  var visible = false;
  var ready = false;
  var settled = false; // a still frame is on the canvas and nothing will move it
  var frame = 0;
  var lastMs = 0;
  var timeS = STILL_S;
  var slowFrames = 0;
  var maxRatio = Math.min(window.devicePixelRatio || 1, 2);

  function shown() {
    return visible && !document.hidden;
  }

  function moving() {
    return !reduced.matches && !settled;
  }

  function schedule() {
    if (!frame && ready && shown() && moving()) frame = requestAnimationFrame(tick);
  }

  function stop() {
    cancelAnimationFrame(frame);
    frame = 0;
    lastMs = 0;
  }

  // Slow machine: 1x pixels first, then a still frame for good.
  function govern(costMs) {
    slowFrames = costMs > 12 ? slowFrames + 1 : 0;
    if (slowFrames < 20) return;
    slowFrames = 0;
    if (ratio > 1) {
      ratio = 1;
      resizeCanvas();
    } else {
      settled = true;
    }
  }

  function tick(now) {
    frame = 0;
    if (!shown() || !moving()) {
      lastMs = 0;
      return;
    }
    if (lastMs && now - lastMs < FRAME_MS_MIN) {
      schedule();
      return;
    }
    if (lastMs) timeS += Math.min(0.05, (now - lastMs) / 1000);
    lastMs = now;
    var began = performance.now();
    draw(timeS);
    govern(performance.now() - began);
    schedule();
  }

  function sync() {
    section.classList.toggle('is-live', shown() && !reduced.matches);
    if (!ready) return;
    if (!shown() || !moving()) stop();
    schedule();
  }

  // Built in small tasks on the first approach, so none of them is long.
  function setup() {
    ctx = canvas.getContext('2d');
    ratio = maxRatio;
    resizeCanvas();
    setTimeout(function () {
      buildCorona();
      setTimeout(function () {
        draw(STILL_S);
        ready = true;
        sync();
      }, 0);
    }, 0);
  }

  var started = false;
  var observer = new IntersectionObserver(function (entries) {
    visible = entries[entries.length - 1].isIntersecting;
    if (visible && !started) {
      started = true;
      setup();
      return;
    }
    sync();
  }, { rootMargin: '150px 0px' });
  observer.observe(box);

  document.addEventListener('visibilitychange', sync);
  reduced.addEventListener('change', function () {
    if (ready && reduced.matches) {
      timeS = STILL_S;
      draw(STILL_S);
    }
    sync();
  });
})();
