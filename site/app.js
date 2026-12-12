/* ==========================================================================
 * NEON SYSTEMS // DROP 01 — neo-grep (neog)
 * Zero-dependency interactive benchmark, memory, binary & parity controller
 * ========================================================================== */
(function () {
  'use strict';

  var METRICS = [
    { id: 'speedup', label: 'Speedup vs rg (×)', hint: 'Longer bar = faster vs rg 16.0.0' },
    { id: 'ms', label: 'Wall Time (ms)', hint: 'Shorter bar = faster median wall time' },
    { id: 'rss', label: 'Peak RSS (MiB)', hint: 'Shorter bar = lower kernel wait4 ru_maxrss' }
  ];

  var state = {
    tabId: 'suite41',
    metric: 'speedup'
  };

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function fmtMs(val) {
    if (val === null || val === undefined || isNaN(val)) return '—';
    return val >= 1000
      ? val.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 }) + ' ms'
      : val.toFixed(2) + ' ms';
  }

  function fmtX(val) {
    if (val === null || val === undefined || isNaN(val)) return '—';
    return val.toFixed(2) + '×';
  }

  function fmtRss(val) {
    if (val === null || val === undefined || isNaN(val)) return '—';
    return val.toFixed(1) + ' MiB';
  }

  function fmtBytes(bytes) {
    return bytes.toLocaleString('en-US') + ' B';
  }

  function geomean(ratios) {
    var valid = ratios.filter(function (r) { return r > 0 && isFinite(r); });
    if (!valid.length) return 1;
    var sumLog = valid.reduce(function (acc, r) { return acc + Math.log(r); }, 0);
    return Math.exp(sumLog / valid.length);
  }

  function getActiveTab(data) {
    for (var i = 0; i < data.tabs.length; i++) {
      if (data.tabs[i].id === state.tabId) return data.tabs[i];
    }
    return data.tabs[0];
  }

  function computeTabStats(tab) {
    var rows = tab.rows.filter(function (r) { return !r.isTotal; });
    var count = rows.length;

    if (tab.summaryStats) {
      var s = tab.summaryStats;
      var totalRow = tab.rows.filter(function (r) { return r.isTotal; })[0] || {};
      return {
        caseCount: s.totalCases,
        rgTotal: s.rgTotalMs,
        bgrepTotal: s.bgrepTotalMs,
        neogTotal: s.neogTotalMs,
        pgoTotal: s.pgoTotalMs,
        pgoRatio: s.pgoVsRg,
        bgrepRatio: s.bgrepVsRg,
        pgoGeomean: s.pgoGeomean,
        bgrepGeomean: s.bgrepGeomean,
        pgoWinsVsRg: s.pgoWinsVsRg,
        bgrepWinsVsRg: s.bgrepWinsVsRg,
        pgoWinsHead: s.pgoWinsHead,
        bgrepWinsHead: s.bgrepWinsHead,
        diffCount: s.diffCount,
        avgRgRss: totalRow.rgRss,
        avgBgrepRss: totalRow.bgrepRss,
        avgPgoRss: totalRow.pgoRss,
        rssSampleCount: totalRow.caseCount
      };
    }

    var rgTotal = 0;
    var bgrepTotal = 0;
    var pgoTotal = 0;
    var pgoRatios = [];
    var bgrepRatios = [];
    var pgoWinsVsRg = 0;
    var bgrepWinsVsRg = 0;
    var pgoWinsHead = 0;
    var bgrepWinsHead = 0;
    var diffCount = 0;
    var rgRssSum = 0;
    var bgrepRssSum = 0;
    var pgoRssSum = 0;
    var rssCount = 0;

    rows.forEach(function (r) {
      rgTotal += r.rgMs;
      bgrepTotal += r.bgrepMs;
      pgoTotal += r.pgoMs;
      pgoRatios.push(r.rgMs / r.pgoMs);
      bgrepRatios.push(r.rgMs / r.bgrepMs);
      if (r.pgoMs < r.rgMs) pgoWinsVsRg++;
      if (r.bgrepMs < r.rgMs) bgrepWinsVsRg++;
      if (r.pgoMs < r.bgrepMs) pgoWinsHead++;
      else if (r.bgrepMs < r.pgoMs) bgrepWinsHead++;
      if (r.bgrepParity === 'DIFF') diffCount++;
      if (r.rgRss !== null && r.bgrepRss !== null && r.pgoRss !== null) {
        rgRssSum += r.rgRss;
        bgrepRssSum += r.bgrepRss;
        pgoRssSum += r.pgoRss;
        rssCount++;
      }
    });

    return {
      caseCount: count,
      rgTotal: rgTotal,
      bgrepTotal: bgrepTotal,
      pgoTotal: pgoTotal,
      pgoRatio: rgTotal / pgoTotal,
      bgrepRatio: rgTotal / bgrepTotal,
      pgoGeomean: geomean(pgoRatios),
      bgrepGeomean: geomean(bgrepRatios),
      pgoWinsVsRg: pgoWinsVsRg,
      bgrepWinsVsRg: bgrepWinsVsRg,
      pgoWinsHead: pgoWinsHead,
      bgrepWinsHead: bgrepWinsHead,
      diffCount: diffCount,
      avgRgRss: rssCount ? rgRssSum / rssCount : null,
      avgBgrepRss: rssCount ? bgrepRssSum / rssCount : null,
      avgPgoRss: rssCount ? pgoRssSum / rssCount : null,
      rssSampleCount: rssCount
    };
  }

  function getRowWinner(row, metric) {
    if (metric === 'rss') {
      if (row.pgoRss === null || row.bgrepRss === null || row.rgRss === null) return null;
      var minRss = Math.min(row.pgoRss, row.bgrepRss, row.rgRss);
      if (row.pgoRss === minRss) return { cls: 'win-neog', text: 'neog-pgo LOWEST RSS' };
      if (row.bgrepRss === minRss) return { cls: 'win-bgrep', text: 'bgrep LOWEST RSS' };
      return { cls: '', text: 'rg LOWEST RSS' };
    }
    var minMs = Math.min(row.pgoMs, row.bgrepMs, row.rgMs);
    if (row.pgoMs === minMs) return { cls: 'win-neog', text: 'neog-pgo WINS' };
    if (row.bgrepMs === minMs) {
      return {
        cls: 'win-bgrep',
        text: row.bgrepParity === 'DIFF' ? 'bgrep FASTER (DIFF)' : 'bgrep WINS'
      };
    }
    return { cls: '', text: 'rg WINS' };
  }

  /* ---- 1. TABS & METRIC TOGGLE ---- */

  function renderTabs(data) {
    var container = document.getElementById('bench-tabs');
    if (!container) return;
    container.innerHTML = '';

    data.tabs.forEach(function (tab, idx) {
      var isActive = tab.id === state.tabId;
      var btn = el('button', 'tab-btn' + (isActive ? ' active' : ''), tab.label);
      btn.type = 'button';
      btn.setAttribute('role', 'tab');
      btn.setAttribute('id', 'tab-' + tab.id);
      btn.setAttribute('aria-selected', isActive ? 'true' : 'false');
      btn.setAttribute('aria-controls', 'bench-chart');
      btn.setAttribute('tabindex', isActive ? '0' : '-1');
      btn.dataset.tabId = tab.id;

      btn.addEventListener('click', function () {
        if (state.tabId === tab.id) return;
        state.tabId = tab.id;
        renderBenchmarkArena(data);
      });

      btn.addEventListener('keydown', function (ev) {
        var nextIdx = null;
        if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % data.tabs.length;
        else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + data.tabs.length) % data.tabs.length;
        else if (ev.key === 'Home') nextIdx = 0;
        else if (ev.key === 'End') nextIdx = data.tabs.length - 1;
        if (nextIdx !== null) {
          ev.preventDefault();
          state.tabId = data.tabs[nextIdx].id;
          renderBenchmarkArena(data);
          var nextBtn = container.querySelector('#tab-' + data.tabs[nextIdx].id);
          if (nextBtn) nextBtn.focus();
        }
      });

      container.appendChild(btn);
    });
  }

  function renderMetricToggle(data) {
    var container = document.getElementById('metric-toggle');
    if (!container) return;
    container.innerHTML = '';

    METRICS.forEach(function (m) {
      var isActive = m.id === state.metric;
      var btn = el('button', 'toggle-btn' + (isActive ? ' active' : ''), m.label);
      btn.type = 'button';
      btn.setAttribute('aria-pressed', isActive ? 'true' : 'false');
      btn.dataset.metric = m.id;

      btn.addEventListener('click', function () {
        if (state.metric === m.id) return;
        state.metric = m.id;
        renderBenchmarkArena(data);
      });

      container.appendChild(btn);
    });
  }

  /* ---- 2. KPI SUMMARY STRIP ---- */

  function makeKpiCard(label, value, sub) {
    var card = el('div', 'kpi-card');
    card.appendChild(el('div', 'kpi-label', label));
    card.appendChild(el('div', 'kpi-value', value));
    card.appendChild(el('div', 'kpi-sub', sub));
    return card;
  }

  // The parity note of the first row where bgrep differs from rg, e.g. "+1,234 binary lines".
  function bgrepDiffText(tab) {
    var row = tab.rows.filter(function (r) { return r.bgrepParityNote; })[0];
    var note = row ? row.bgrepParityNote : '';
    var inner = note.indexOf('(') >= 0 ? note.slice(note.indexOf('(') + 1, note.lastIndexOf(')')) : note;
    return 'neog 100% exact · bgrep ' + (inner || 'differs');
  }

  function renderSummary(tab) {
    var container = document.getElementById('bench-summary');
    if (!container) return;
    container.innerHTML = '';

    var s = computeTabStats(tab);

    if (state.metric === 'rss') {
      var pgoRssLabel = s.avgPgoRss !== null ? fmtRss(s.avgPgoRss) : '—';
      var bgRssLabel = s.avgBgrepRss !== null ? fmtRss(s.avgBgrepRss) : '—';
      var rgRssLabel = s.avgRgRss !== null ? fmtRss(s.avgRgRss) : '—';
      var pgoCut = (s.avgRgRss && s.avgPgoRss) ? (s.avgRgRss / s.avgPgoRss).toFixed(1) + '× lower than rg' : '—';
      var bgCut = (s.avgRgRss && s.avgBgrepRss) ? (s.avgRgRss / s.avgBgrepRss).toFixed(1) + '× lower than rg' : '—';

      container.appendChild(
        makeKpiCard('neog-pgo · AVG PEAK RSS', pgoRssLabel, pgoCut + ' (' + s.rssSampleCount + ' cases)')
      );
      container.appendChild(
        makeKpiCard('bgrep 0.1.7 · AVG PEAK RSS', bgRssLabel, bgCut + ' (wait4 ru_maxrss)')
      );
      container.appendChild(
        makeKpiCard('rg 16.0.0 · BASELINE RSS', rgRssLabel, 'mmap-backed reference footprint')
      );
      container.appendChild(
        makeKpiCard(
          'PARITY STATUS',
          s.diffCount ? '1 DIFF (bgrep)' : '100% EXACT',
          s.diffCount
            ? bgrepDiffText(tab)
            : 'All ' + s.caseCount + ' cases verified against rg 16.0.0'
        )
      );
      return;
    }

    var isSuite41 = tab.id === 'suite41';

    container.appendChild(
      makeKpiCard(
        isSuite41 ? 'neog-pgo · 41-CASE TOTAL' : 'neog-pgo · TAB TOTAL',
        state.metric === 'speedup' ? fmtX(s.pgoRatio) : fmtMs(s.pgoTotal),
        (state.metric === 'speedup' ? fmtMs(s.pgoTotal) : fmtX(s.pgoRatio) + ' vs rg') +
          ' · geomean ' + fmtX(s.pgoGeomean) + ' · ' + s.pgoWinsVsRg + '/' + s.caseCount + ' vs rg'
      )
    );

    container.appendChild(
      makeKpiCard(
        isSuite41 ? 'bgrep 0.1.7 · 41-CASE TOTAL' : 'bgrep 0.1.7 · TAB TOTAL',
        state.metric === 'speedup' ? fmtX(s.bgrepRatio) : fmtMs(s.bgrepTotal),
        (state.metric === 'speedup' ? fmtMs(s.bgrepTotal) : fmtX(s.bgrepRatio) + ' vs rg') +
          ' · geomean ' + fmtX(s.bgrepGeomean) + ' · ' + s.bgrepWinsVsRg + '/' + s.caseCount + ' vs rg'
      )
    );

    container.appendChild(
      makeKpiCard(
        'rg 16.0.0 · BASELINE',
        state.metric === 'speedup' ? '1.00×' : fmtMs(s.rgTotal),
        (state.metric === 'speedup' ? fmtMs(s.rgTotal) + ' · ' : '') +
          (isSuite41 ? 'neog (no PGO): ' + fmtMs(s.neogTotal) : s.caseCount + ' cases · piped stdout')
      )
    );

    var verdictVal;
    var verdictSub;
    if (isSuite41) {
      verdictVal = s.pgoTotal <= Math.min(s.bgrepTotal, s.neogTotal) ? 'neog-pgo #1' : 'neog-pgo not #1';
      verdictSub = fmtMs(s.pgoTotal) + ' vs ' + fmtMs(s.bgrepTotal) + ' · 100% parity (' + s.caseCount + '/' + s.caseCount + ')';
    } else if (s.diffCount > 0) {
      verdictVal = '1 PARITY DIFF';
      verdictSub = bgrepDiffText(tab);
    } else if (s.pgoWinsHead === s.caseCount) {
      verdictVal = 'neog ' + s.pgoWinsHead + '/' + s.caseCount + ' SWEEP';
      verdictSub = 'Beats both rg & bgrep on every case · 100% parity';
    } else {
      verdictVal = 'neog ' + s.pgoWinsHead + ' · bgrep ' + s.bgrepWinsHead;
      verdictSub = 'Head-to-head wins (' + s.caseCount + ' cases) · 100% parity';
    }

    container.appendChild(makeKpiCard('HEAD-TO-HEAD / PARITY', verdictVal, verdictSub));
  }

  /* ---- 3. HORIZONTAL BAR CHART ---- */

  function buildBarRow(label, fillClass, pct, readoutText) {
    var row = el('div', 'bar-row');
    row.appendChild(el('span', 'bar-label', label));

    var track = el('div', 'bar-track');
    var fill = el('div', 'bar-fill ' + fillClass);
    var clamped = Math.max(0, Math.min(100, pct));
    fill.style.width = clamped.toFixed(1) + '%';
    track.appendChild(fill);
    row.appendChild(track);

    row.appendChild(el('span', 'bar-val', readoutText));
    return row;
  }

  function makeSwatch(color) {
    var sw = el('span');
    sw.style.display = 'inline-block';
    sw.style.width = '11px';
    sw.style.height = '11px';
    sw.style.background = color;
    sw.style.border = '1.5px solid #0a0a0a';
    sw.style.marginRight = '5px';
    sw.style.verticalAlign = '-1px';
    return sw;
  }

  function renderChart(tab) {
    var container = document.getElementById('bench-chart');
    if (!container) return;
    container.innerHTML = '';

    var activeMetric = METRICS.filter(function (m) { return m.id === state.metric; })[0] || METRICS[0];
    var showNeogBase = tab.id === 'suite41';

    // Compact legend & subtitle bar styled cleanly with site tokens
    var legendBar = el('div', 'bench-row');
    legendBar.style.background = '#111318';
    legendBar.style.color = '#e8e6df';
    legendBar.style.padding = '12px 16px';
    legendBar.style.display = 'flex';
    legendBar.style.flexWrap = 'wrap';
    legendBar.style.alignItems = 'center';
    legendBar.style.justifyContent = 'space-between';
    legendBar.style.gap = '10px 16px';

    var subText = el('span', null, tab.subtitle);
    subText.style.fontFamily = 'var(--font-mono)';
    subText.style.fontSize = '0.78rem';
    subText.style.fontWeight = '700';
    subText.style.color = '#d7dce6';
    legendBar.appendChild(subText);

    var legendRight = el('div');
    legendRight.style.display = 'flex';
    legendRight.style.flexWrap = 'wrap';
    legendRight.style.alignItems = 'center';
    legendRight.style.gap = '12px';
    legendRight.style.fontFamily = 'var(--font-mono)';
    legendRight.style.fontSize = '0.74rem';
    legendRight.style.fontWeight = '800';

    var items = [
      { color: '#00f5ff', text: 'neog-pgo' },
      { color: '#ffb800', text: 'bgrep 0.1.7' }
    ];
    if (showNeogBase) {
      items.push({ color: '#7b8496', text: 'neog (no PGO)' });
    }
    items.push({ color: '#ff0044', text: 'rg 16.0.0' });

    items.forEach(function (it) {
      var sp = el('span');
      sp.appendChild(makeSwatch(it.color));
      sp.appendChild(document.createTextNode(it.text));
      legendRight.appendChild(sp);
    });

    var hintBadge = el('span', null, activeMetric.hint);
    hintBadge.style.color = '#c8ff00';
    hintBadge.style.borderLeft = '2px solid rgba(255,255,255,0.22)';
    hintBadge.style.paddingLeft = '10px';
    legendRight.appendChild(hintBadge);

    legendBar.appendChild(legendRight);
    container.appendChild(legendBar);

    var lastGroup = null;
    var groupSet = {};
    tab.rows.forEach(function (r) { if (r.group && !r.isTotal) groupSet[r.group] = true; });
    var multiGroup = Object.keys(groupSet).length > 1;

    tab.rows.forEach(function (row) {
      if (multiGroup && row.group && row.group !== lastGroup && !row.isTotal) {
        lastGroup = row.group;
        var grp = el('div');
        grp.style.fontFamily = 'var(--font-mono)';
        grp.style.fontSize = '0.76rem';
        grp.style.fontWeight = '800';
        grp.style.letterSpacing = '0.1em';
        grp.style.textTransform = 'uppercase';
        grp.style.padding = '5px 12px';
        grp.style.background = '#0a0a0a';
        grp.style.color = '#00f5ff';
        grp.style.border = '2px solid #0a0a0a';
        grp.style.alignSelf = 'flex-start';
        grp.style.marginTop = '4px';
        grp.textContent = '// ' + row.group;
        container.appendChild(grp);
      }

      var card = el('div', 'bench-row');
      if (row.isTotal) {
        card.style.borderTopWidth = '6px';
        card.style.borderTopColor = '#00f5ff';
        card.style.background = '#ffffff';
      }

      var head = el('div', 'bench-row-head');

      var left = el('div');
      left.style.display = 'flex';
      left.style.flexDirection = 'column';
      left.style.gap = '3px';
      left.appendChild(el('div', 'bench-name', row.name));

      if (row.cmd) {
        var cmdEl = el('div', null, row.cmd);
        cmdEl.style.fontFamily = 'var(--font-mono)';
        cmdEl.style.fontSize = '0.74rem';
        cmdEl.style.color = '#424754';
        cmdEl.style.wordBreak = 'break-word';
        left.appendChild(cmdEl);
      }
      head.appendChild(left);

      var badges = el('div', 'bench-badges');
      var winner = getRowWinner(row, state.metric);
      if (winner) {
        badges.appendChild(el('span', 'bench-badge' + (winner.cls ? ' ' + winner.cls : ''), winner.text));
      }
      if (row.bgrepParity === 'DIFF') {
        badges.appendChild(
          el('span', 'bench-badge diff-warn', 'bgrep: ' + (row.bgrepParityNote || 'PARITY DIFF'))
        );
      }
      head.appendChild(badges);
      card.appendChild(head);

      var stack = el('div', 'bar-stack');

      if (state.metric === 'rss') {
        if (row.pgoRss === null || row.bgrepRss === null || row.rgRss === null) {
          var na = el('div', null, 'Peak RSS not captured for the -j1 wall-time proof table — switch to Speedup or Wall Time.');
          na.style.fontFamily = 'var(--font-mono)';
          na.style.fontSize = '0.78rem';
          na.style.color = '#424754';
          na.style.fontStyle = 'italic';
          stack.appendChild(na);
        } else {
          var rssVals = [row.pgoRss, row.bgrepRss, row.rgRss];
          if (showNeogBase && row.neogRss !== null) rssVals.push(row.neogRss);
          var maxRss = Math.max.apply(null, rssVals) || 1;
          var pctRss = function (v) { return Math.max(2.5, (v / maxRss) * 100); };

          stack.appendChild(
            buildBarRow(
              'neog-pgo',
              'neog',
              pctRss(row.pgoRss),
              fmtRss(row.pgoRss) + (row.rgRss > row.pgoRss ? ' (' + (row.rgRss / row.pgoRss).toFixed(1) + '×↓)' : '')
            )
          );
          stack.appendChild(
            buildBarRow(
              'bgrep 0.1.7',
              'bgrep',
              pctRss(row.bgrepRss),
              fmtRss(row.bgrepRss) + (row.rgRss > row.bgrepRss ? ' (' + (row.rgRss / row.bgrepRss).toFixed(1) + '×↓)' : '')
            )
          );
          if (showNeogBase && row.neogRss !== null) {
            stack.appendChild(buildBarRow('neog', 'neog-base', pctRss(row.neogRss), fmtRss(row.neogRss)));
          }
          stack.appendChild(buildBarRow('rg 16.0.0', 'rg', pctRss(row.rgRss), fmtRss(row.rgRss)));
        }
      } else if (state.metric === 'ms') {
        var msVals = [row.pgoMs, row.bgrepMs, row.rgMs];
        if (showNeogBase && row.neogMs !== null) msVals.push(row.neogMs);
        var maxMs = Math.max.apply(null, msVals) || 1;
        var pctMs = function (v) { return Math.max(2.5, (v / maxMs) * 100); };

        stack.appendChild(
          buildBarRow('neog-pgo', 'neog', pctMs(row.pgoMs), fmtMs(row.pgoMs) + ' · ' + fmtX(row.rgMs / row.pgoMs))
        );
        stack.appendChild(
          buildBarRow('bgrep 0.1.7', 'bgrep', pctMs(row.bgrepMs), fmtMs(row.bgrepMs) + ' · ' + fmtX(row.rgMs / row.bgrepMs))
        );
        if (showNeogBase && row.neogMs !== null) {
          stack.appendChild(
            buildBarRow('neog', 'neog-base', pctMs(row.neogMs), fmtMs(row.neogMs) + ' · ' + fmtX(row.rgMs / row.neogMs))
          );
        }
        stack.appendChild(buildBarRow('rg 16.0.0', 'rg', pctMs(row.rgMs), fmtMs(row.rgMs) + ' · 1.00×'));
      } else {
        // Default: Speedup vs rg (×)
        var pgoX = row.rgMs / row.pgoMs;
        var bgX = row.rgMs / row.bgrepMs;
        var neogX = (showNeogBase && row.neogMs) ? (row.rgMs / row.neogMs) : 0;
        var maxX = Math.max(1.0, pgoX, bgX, neogX);
        var pctX = function (v) { return Math.max(3, (v / maxX) * 100); };

        stack.appendChild(
          buildBarRow('neog-pgo', 'neog', pctX(pgoX), fmtX(pgoX) + ' (' + fmtMs(row.pgoMs) + ')')
        );
        stack.appendChild(
          buildBarRow('bgrep 0.1.7', 'bgrep', pctX(bgX), fmtX(bgX) + ' (' + fmtMs(row.bgrepMs) + ')')
        );
        if (showNeogBase && row.neogMs !== null) {
          stack.appendChild(
            buildBarRow('neog', 'neog-base', pctX(neogX), fmtX(neogX) + ' (' + fmtMs(row.neogMs) + ')')
          );
        }
        stack.appendChild(
          buildBarRow('rg 16.0.0', 'rg', pctX(1.0), '1.00× (' + fmtMs(row.rgMs) + ')')
        );
      }

      card.appendChild(stack);
      container.appendChild(card);
    });
  }

  function renderNote(tab) {
    var container = document.getElementById('bench-note');
    if (!container) return;
    container.innerHTML = '';

    var strong = el('strong', null, 'TECHNICAL TAKEAWAY // ');
    container.appendChild(strong);
    container.appendChild(document.createTextNode(tab.note));
  }

  function renderBenchmarkArena(data) {
    var tab = getActiveTab(data);
    renderTabs(data);
    renderMetricToggle(data);
    renderSummary(tab);
    renderChart(tab);
    renderNote(tab);
  }

  /* ---- 4. PEAK RSS HIGHLIGHTS GRID ---- */

  function renderRssGrid(data) {
    var container = document.getElementById('rss-grid');
    if (!container) return;
    container.innerHTML = '';

    data.rssHighlights.forEach(function (item) {
      var card = el('div', 'rss-card');

      var head = el('div', 'bench-row-head');
      head.style.marginBottom = '10px';
      head.style.paddingBottom = '8px';

      var titleBox = el('div');
      var h4 = el('h4', null, item.title);
      h4.style.marginBottom = '2px';
      titleBox.appendChild(h4);

      var sub = el('div', null, item.workload);
      sub.style.fontFamily = 'var(--font-mono)';
      sub.style.fontSize = '0.73rem';
      sub.style.color = '#424754';
      titleBox.appendChild(sub);
      head.appendChild(titleBox);

      head.appendChild(
        el('span', 'bench-badge ' + (item.winner === 'neog' ? 'win-neog' : 'win-bgrep'), item.callout)
      );
      card.appendChild(head);

      var maxRss = Math.max(item.rg, item.bgrep, item.pgo) || 1;
      var pct = function (v) { return Math.max(3, (v / maxRss) * 100); };

      var stack = el('div', 'bar-stack');
      stack.appendChild(buildBarRow('neog-pgo', 'neog', pct(item.pgo), fmtRss(item.pgo)));
      stack.appendChild(buildBarRow('bgrep 0.1.7', 'bgrep', pct(item.bgrep), fmtRss(item.bgrep)));
      stack.appendChild(buildBarRow('rg 16.0.0', 'rg', pct(item.rg), fmtRss(item.rg)));
      card.appendChild(stack);

      card.appendChild(el('p', null, item.note));
      container.appendChild(card);
    });
  }

  /* ---- 5. BINARY FOOTPRINT GRID ---- */

  function renderBinaryGrid(data) {
    var container = document.getElementById('binary-grid');
    if (!container) return;
    container.innerHTML = '';

    var maxBytes = Math.max.apply(
      null,
      data.binaries.map(function (b) { return b.bytes; })
    ) || 1;

    data.binaries.forEach(function (bin) {
      var card = el('div', 'bin-card');
      if (bin.featured) {
        card.style.borderTopWidth = '5px';
        card.style.borderTopColor = '#00f5ff';
      }

      var head = el('div', 'bench-row-head');
      head.style.marginBottom = '10px';
      head.style.paddingBottom = '8px';

      var titleWrap = el('div');
      var h4 = el('h4', null, bin.name);
      h4.style.marginBottom = '2px';
      titleWrap.appendChild(h4);

      if (bin.tag) {
        var tagEl = el('div', null, bin.tag);
        tagEl.style.fontFamily = 'var(--font-mono)';
        tagEl.style.fontSize = '0.7rem';
        tagEl.style.fontWeight = '800';
        tagEl.style.color = '#424754';
        tagEl.style.letterSpacing = '0.06em';
        titleWrap.appendChild(tagEl);
      }
      head.appendChild(titleWrap);

      var sizeBadge = el(
        'span',
        'bench-badge' + (bin.featured ? ' win-neog' : (bin.cls === 'bgrep' ? ' win-bgrep' : '')),
        bin.mib.toFixed(2) + ' MiB · ' + fmtBytes(bin.bytes)
      );
      head.appendChild(sizeBadge);
      card.appendChild(head);

      var stack = el('div', 'bar-stack');
      stack.appendChild(
        buildBarRow(bin.name, bin.cls, (bin.bytes / maxBytes) * 100, bin.mib.toFixed(2) + ' MiB')
      );
      card.appendChild(stack);

      var deps = el('div', 'bench-badges');
      deps.style.marginTop = '10px';
      var lddLabel = el('span', null, 'LDD:');
      lddLabel.style.fontFamily = 'var(--font-mono)';
      lddLabel.style.fontSize = '0.7rem';
      lddLabel.style.fontWeight = '800';
      lddLabel.style.color = '#424754';
      deps.appendChild(lddLabel);

      bin.deps.forEach(function (d) {
        var depPill = el('span', 'bench-badge', d);
        depPill.style.textTransform = 'none';
        depPill.style.fontSize = '0.7rem';
        deps.appendChild(depPill);
      });
      card.appendChild(deps);

      card.appendChild(el('p', null, bin.notes));
      container.appendChild(card);
    });
  }

  /* ---- 6. PARITY & FEATURE MATRIX ---- */

  function renderParityMatrix(data) {
    var container = document.getElementById('parity-matrix');
    if (!container) return;
    container.innerHTML = '';

    var table = el('table', 'matrix-table');

    var thead = el('thead');
    var headRow = el('tr');
    ['Capability / Verification', 'rg 16.0.0', 'neog (' + data.meta.commit + ')', 'bgrep 0.1.7'].forEach(function (h) {
      headRow.appendChild(el('th', null, h));
    });
    thead.appendChild(headRow);
    table.appendChild(thead);

    var tbody = el('tbody');
    data.parityMatrix.rows.forEach(function (row) {
      var tr = el('tr');
      var featTd = el('td', null, row.feature);
      featTd.style.fontWeight = '700';
      tr.appendChild(featTd);

      ['rg', 'neog', 'bgrep'].forEach(function (key) {
        var cell = row[key];
        var td = el('td');
        var pillCls =
          cell.status === 'yes'
            ? 'pill-yes'
            : cell.status === 'no'
              ? 'pill-no'
              : 'pill-partial';
        td.appendChild(el('span', pillCls, cell.text));
        tr.appendChild(td);
      });

      tbody.appendChild(tr);
    });
    table.appendChild(tbody);
    container.appendChild(table);
  }

  /* ---- 7. COPY BUTTONS ---- */

  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      return navigator.clipboard.writeText(text);
    }
    return new Promise(function (resolve, reject) {
      try {
        var ta = document.createElement('textarea');
        ta.value = text;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.left = '-9999px';
        document.body.appendChild(ta);
        ta.select();
        var ok = document.execCommand('copy');
        document.body.removeChild(ta);
        if (ok) resolve();
        else reject(new Error('execCommand copy failed'));
      } catch (err) {
        reject(err);
      }
    });
  }

  function bindCopyButtons() {
    var buttons = document.querySelectorAll('button.copy-btn[data-copy]');
    buttons.forEach(function (btn) {
      var originalLabel = btn.textContent.trim() || 'COPY';
      var timerId = null;

      btn.addEventListener('click', function () {
        var payload = btn.getAttribute('data-copy');
        if (!payload) return;

        copyText(payload)
          .then(function () {
            btn.classList.add('copied');
            btn.textContent = 'COPIED!';
            if (timerId) clearTimeout(timerId);
            timerId = setTimeout(function () {
              btn.classList.remove('copied');
              btn.textContent = originalLabel;
              timerId = null;
            }, 1600);
          })
          .catch(function () {
            btn.textContent = 'COPY FAILED';
            if (timerId) clearTimeout(timerId);
            timerId = setTimeout(function () {
              btn.textContent = originalLabel;
              timerId = null;
            }, 1600);
          });
      });
    });
  }

  /* ---- INIT ---- */

  function init() {
    var data = window.NEON_BENCH_DATA;
    if (!data || !Array.isArray(data.tabs)) return;

    renderBenchmarkArena(data);
    renderRssGrid(data);
    renderBinaryGrid(data);
    renderParityMatrix(data);
    bindCopyButtons();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
