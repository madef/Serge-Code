// The one script of the follow-up site. It writes times in the reader's own
// time, and runs the viewer that compares the versions of screenshots: the
// chosen versions of the chosen screens side by side, or two versions under
// a divider. No library, nothing loaded.
(function () {
  'use strict';

  var lang = document.documentElement.lang || 'en';

  function el(tag, attrs) {
    var node = document.createElement(tag);
    for (var key in attrs || {}) {
      if (key === 'class') node.className = attrs[key];
      else if (key === 'text') node.textContent = attrs[key];
      else node.setAttribute(key, attrs[key]);
    }
    for (var i = 2; i < arguments.length; i++) {
      var child = arguments[i];
      if (child) node.append(child);
    }
    return node;
  }

  function icon(name) {
    var space = 'http://www.w3.org/2000/svg';
    var svg = document.createElementNS(space, 'svg');
    svg.setAttribute('class', 'icon');
    svg.setAttribute('aria-hidden', 'true');
    var use = document.createElementNS(space, 'use');
    use.setAttribute('href', '#i-' + name);
    svg.append(use);
    return svg;
  }

  // ----- Times -----

  var thisYear = new Date().getFullYear();
  function when(ms, short) {
    var date = new Date(ms);
    var options = { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' };
    if (date.getFullYear() !== thisYear) options.year = 'numeric';
    if (short && date.toDateString() === new Date().toDateString()) options = { hour: '2-digit', minute: '2-digit' };
    try {
      return new Intl.DateTimeFormat(lang, options).format(date);
    } catch (error) {
      return date.toLocaleString();
    }
  }

  document.querySelectorAll('time[data-ms]').forEach(function (time) {
    var ms = Number(time.dataset.ms);
    if (!ms) return;
    time.title = new Date(ms).toLocaleString(lang);
    time.textContent = when(ms, false);
  });

  // ----- The viewer -----

  function viewer(root, data) {
    var t = data.t;
    var versions = data.versions.map(function (version) {
      var scenes = {};
      version.files.forEach(function (file) {
        var parts = /^(.+)-(\d+)\.png$/.exec(file);
        var page = parts ? parts[1] : file.replace(/\.png$/, '');
        var width = parts ? Number(parts[2]) : 0;
        scenes[page + '@' + width] = file;
      });
      return { session: version.session, number: version.number, time: version.time, base: version.base, scenes: scenes, pages: version.pages || [], prints: version.prints || {} };
    });

    // The sessions that have versions, the one that changed last first.
    var sessions = [];
    versions.forEach(function (version) {
      var known = sessions.filter(function (s) { return s.id === version.session; })[0];
      if (!known) sessions.push(known = { id: version.session, time: 0, versions: [] });
      known.versions.push(version);
      known.time = Math.max(known.time, version.time);
    });
    sessions.forEach(function (session) {
      session.versions.sort(function (a, b) { return a.number - b.number; });
    });
    sessions.sort(function (a, b) { return b.time - a.time; });

    var state = { session: sessions[0].id, picked: [], pages: [], width: 0, mode: 'grid', split: 50 };
    // What the last choice has to say, shown once under the versions.
    var message = '';
    // What the chosen session has: its versions, its pages in the order they are followed, their widths.
    var list = [];
    var order = [];
    var named = {};
    var widthsOf = {};

    function enter(id) {
      var session = sessions.filter(function (s) { return s.id === id; })[0] || sessions[0];
      state.session = session.id;
      list = session.versions;
      order = [];
      named = {};
      widthsOf = {};
      // The newest version says how pages are called and in which order they come.
      list.slice().reverse().forEach(function (version) {
        version.pages.forEach(function (page) {
          if (!named[page[0]]) named[page[0]] = page[1];
          if (order.indexOf(page[0]) < 0) order.push(page[0]);
        });
      });
      var extra = [];
      list.forEach(function (version) {
        Object.keys(version.scenes).forEach(function (scene) {
          var cut = scene.lastIndexOf('@');
          var page = scene.slice(0, cut);
          var width = Number(scene.slice(cut + 1));
          if (!widthsOf[page]) widthsOf[page] = [];
          if (widthsOf[page].indexOf(width) < 0) widthsOf[page].push(width);
          if (order.indexOf(page) < 0 && extra.indexOf(page) < 0) extra.push(page);
        });
      });
      order = order.filter(function (page) { return widthsOf[page]; }).concat(extra.sort());
      order.forEach(function (page) {
        widthsOf[page].sort(function (a, b) { return a - b; });
      });
      state.pages = state.pages.filter(function (page) { return order.indexOf(page) >= 0; });
      if (!state.pages.length) state.pages = [order[0]];
      state.picked = state.picked.filter(byNumber);
    }

    function byNumber(number) {
      for (var i = 0; i < list.length; i++) if (list[i].number === number) return list[i];
      return null;
    }
    // Every width the chosen pages were taken at.
    function widthsShown() {
      var all = [];
      state.pages.forEach(function (page) {
        (widthsOf[page] || []).forEach(function (width) {
          if (all.indexOf(width) < 0) all.push(width);
        });
      });
      return all.sort(function (a, b) { return a - b; });
    }
    function nearest(widths, wanted) {
      if (!widths.length) return 0;
      if (widths.indexOf(wanted) >= 0) return wanted;
      // On a small screen the phone's screenshots, else the widest.
      if (!wanted) return window.innerWidth < 700 ? widths[0] : widths[widths.length - 1];
      return widths.reduce(function (best, width) { return Math.abs(width - wanted) < Math.abs(best - wanted) ? width : best; }, widths[0]);
    }
    // The width a page is shown at: the chosen one, or the closest it has.
    function widthFor(page) {
      return nearest(widthsOf[page] || [], state.width);
    }
    function fileOf(version, page) {
      return version.scenes[page + '@' + widthFor(page)];
    }
    function shown() {
      return list.filter(function (version) { return state.picked.indexOf(version.number) >= 0; });
    }

    // Whether a page looks different in two versions, at any width.
    function differs(page, one, other) {
      return (widthsOf[page] || []).some(function (width) {
        var a = one.scenes[page + '@' + width];
        var b = other.scenes[page + '@' + width];
        if (!a || !b) return a !== b;
        return !one.prints[a] || one.prints[a] !== other.prints[b];
      });
    }

    // A version is opened next to the one before it: that is what it
    // changed. Unless screens were asked for, those it changed are shown.
    function open(number, keepPages) {
      var at = list.indexOf(byNumber(number));
      if (at < 0) at = list.length - 1;
      state.picked = (at > 0 ? [list[at - 1].number] : []).concat([list[at].number]);
      state.mode = state.picked.length === 2 ? 'slider' : 'grid';
      if (keepPages || at === 0) return;
      var changed = order.filter(function (page) { return differs(page, list[at - 1], list[at]); });
      if (changed.length) state.pages = changed;
    }

    function fromAddress() {
      var hash = decodeURIComponent(location.hash.slice(1));
      var asked = {};
      if (hash.indexOf('=') > 0) {
        hash.split('&').forEach(function (part) {
          var cut = part.indexOf('=');
          asked[part.slice(0, cut)] = part.slice(cut + 1);
        });
      } else if (/^v\d+$/.test(hash)) {
        asked.v = hash.slice(1);
      }
      enter(asked.s || state.session);
      if (asked.p) {
        var pages = asked.p.split(',').filter(function (page) { return order.indexOf(page) >= 0; });
        if (pages.length) state.pages = pages;
      }
      state.width = nearest(widthsShown(), Number(asked.w) || state.width);
      var numbers = (asked.v || '').split(',').filter(function (n) { return /^\d+$/.test(n); }).map(Number).filter(byNumber);
      if (numbers.length > 1 || (numbers.length && asked.m)) {
        state.picked = numbers;
        state.mode = asked.m === 'slider' || (!asked.m && numbers.length === 2) ? 'slider' : 'grid';
      } else {
        open(numbers.length ? numbers[0] : -1, Boolean(asked.p));
        state.width = nearest(widthsShown(), Number(asked.w) || state.width);
      }
      if (state.mode === 'slider' && state.picked.length !== 2) state.mode = 'grid';
      return Boolean(asked.v);
    }

    function toAddress() {
      var hash = '#' + (data.across ? 's=' + encodeURIComponent(state.session) + '&' : '') + 'v=' + shown().map(function (v) { return v.number; }).join(',') +
        '&p=' + state.pages.map(encodeURIComponent).join(',') + '&w=' + state.width + '&m=' + state.mode;
      try {
        history.replaceState(null, '', hash);
      } catch (error) { /* an address that cannot be rewritten changes nothing */ }
    }

    // ----- What is chosen: the session, the versions, the screens, the width, the view -----

    function row(label, content, extra) {
      return el('div', { class: 'viewer-row' }, el('span', { class: 'viewer-label', text: label }), content, extra);
    }
    function textButton(text, action) {
      var button = el('button', { class: 'text-button', type: 'button', text: text });
      button.addEventListener('click', function () {
        action();
        render();
      });
      return button;
    }

    var sessionRow = null;
    var sessionPills = el('div', { class: 'viewer-scroll', role: 'group', 'aria-label': t.session });
    if (data.across && sessions.length > 1) {
      sessions.forEach(function (session) {
        var pill = el('button', { class: 'pill', type: 'button' }, el('code', { text: session.id }), el('span', { class: 'muted', text: when(session.time, true) }));
        pill.dataset.session = session.id;
        pill.addEventListener('click', function () {
          state.picked = [];
          state.pages = [];
          enter(session.id);
          open(-1, false);
          state.width = nearest(widthsShown(), state.width);
          render();
        });
        sessionPills.append(pill);
      });
      sessionRow = row(t.session, sessionPills);
    }

    var chips = el('div', { class: 'viewer-scroll', role: 'group', 'aria-label': t.versions });
    var pages = el('div', { class: 'viewer-scroll', role: 'group', 'aria-label': t.pages });
    var widths = el('div', { class: 'segments', role: 'group', 'aria-label': t.widths });
    var modes = el('div', { class: 'segments', role: 'group', 'aria-label': t.view });
    [['grid', 'columns', t.grid], ['slider', 'slider', t.slider]].forEach(function (mode) {
      var button = el('button', { class: 'segment', type: 'button', title: mode[2] }, icon(mode[1]), el('span', { class: 'segment-text', text: mode[2] }));
      button.dataset.mode = mode[0];
      button.addEventListener('click', function () {
        setMode(mode[0]);
        render();
      });
      modes.append(button);
    });

    function setMode(mode) {
      state.mode = mode;
      if (mode !== 'slider') return;
      // The slider compares two versions: the two latest of those shown, or the one shown and the one next to it.
      var pair = shown().slice(-2);
      if (pair.length < 2 && list.length > 1) {
        var at = pair.length ? list.indexOf(pair[0]) : list.length - 1;
        pair = at > 0 ? [list[at - 1], list[at]] : [list[0], list[1]];
      }
      if (pair.length < 2) {
        state.mode = 'grid';
        message = t.needTwo;
        return;
      }
      state.picked = pair.map(function (version) { return version.number; });
    }

    function toggle(version) {
      var at = state.picked.indexOf(version.number);
      if (state.mode === 'slider') {
        // Always two: the new one takes the place of the one chosen first.
        if (at < 0) state.picked = [state.picked[1], version.number];
        else message = t.pickTwo;
        return;
      }
      if (at < 0) state.picked.push(version.number);
      else if (state.picked.length > 1) state.picked.splice(at, 1);
    }

    function togglePage(page) {
      var at = state.pages.indexOf(page);
      if (at < 0) state.pages.push(page);
      else if (state.pages.length > 1) state.pages.splice(at, 1);
      // Screens stay in the order the project follows them.
      state.pages.sort(function (a, b) { return order.indexOf(a) - order.indexOf(b); });
      state.width = nearest(widthsShown(), state.width);
    }

    var allVersions = textButton(t.all, function () {
      state.mode = 'grid';
      state.picked = list.map(function (version) { return version.number; });
    });
    var allPages = textButton(t.all, function () {
      state.pages = order.slice();
      state.width = nearest(widthsShown(), state.width);
    });
    var note = el('p', { class: 'viewer-note', 'aria-live': 'polite' });
    var stage = el('div', { class: 'viewer-stage' });

    root.replaceChildren(
      el('div', { class: 'viewer-choices' },
        sessionRow,
        row(t.versions, chips, allVersions),
        row(t.pages, pages, allPages),
        el('div', { class: 'viewer-row viewer-tools' }, widths, modes)),
      note,
      stage
    );

    // ----- The stage -----

    function caption(version, page, right) {
      var file = fileOf(version, page);
      var line = el('div', { class: 'pane-caption' + (right ? ' is-right' : '') },
        el('span', { class: 'number', text: 'V' + version.number }),
        el('span', { class: 'muted', text: version.number === 0 ? t.origin : when(version.time, true) }));
      if (file) {
        line.append(el('a', { class: 'icon-button', href: version.base + encodeURIComponent(file), target: '_blank', rel: 'noopener', title: t.open, 'aria-label': t.open }, icon('external')));
      }
      return line;
    }

    function image(version, page, extra) {
      return el('img', { src: version.base + encodeURIComponent(fileOf(version, page)), alt: 'V' + version.number + ' · ' + (named[page] || page), draggable: 'false', decoding: 'async', class: extra || '' });
    }

    // The width a screenshot was taken at is the widest it is drawn.
    function bound(node, page) {
      var width = widthFor(page);
      if (width) node.style.maxWidth = width + 'px';
    }

    function missing() {
      return el('div', { class: 'pane-missing', text: t.missing });
    }

    function grid(versionsShown, page) {
      var panes = el('div', { class: 'panes' });
      var room = stage.clientWidth || root.clientWidth || 800;
      var least = window.innerWidth < 700 ? 150 : 260;
      var columns = Math.max(1, Math.min(versionsShown.length, Math.floor((room + 16) / (least + 16))));
      panes.style.setProperty('--columns', String(columns));
      versionsShown.forEach(function (version) {
        var shot = el('div', { class: 'pane-shot' });
        if (fileOf(version, page)) {
          shot.append(image(version, page));
          bound(shot, page);
        } else {
          shot.append(missing());
        }
        panes.append(el('figure', { class: 'pane' }, caption(version, page, false), shot));
      });
      return panes;
    }

    function slider(left, right, page) {
      var frame = el('div', { class: 'split-frame' }, image(right, page, 'is-right'), image(left, page, 'is-left'));
      var handle = el('div', { class: 'split-handle', role: 'slider', tabindex: '0', 'aria-label': t.divider, 'aria-valuemin': '0', 'aria-valuemax': '100' }, el('span', { class: 'split-grip' }, icon('arrows')));
      frame.append(handle);
      bound(frame, page);

      function place(value) {
        state.split = Math.max(0, Math.min(100, value));
        frame.style.setProperty('--split', state.split + '%');
        handle.setAttribute('aria-valuenow', String(Math.round(state.split)));
        handle.setAttribute('aria-valuetext', 'V' + left.number + ' · ' + Math.round(state.split) + ' % / V' + right.number + ' · ' + Math.round(100 - state.split) + ' %');
      }
      function follow(event) {
        var box = frame.getBoundingClientRect();
        if (box.width > 0) place(((event.clientX - box.left) / box.width) * 100);
      }
      var held = false;
      frame.addEventListener('pointerdown', function (event) {
        if (event.button !== 0) return;
        // A finger moves the divider by its grip only: anywhere else it scrolls the page.
        if (event.pointerType !== 'mouse' && !handle.contains(event.target)) return;
        held = true;
        frame.setPointerCapture(event.pointerId);
        follow(event);
        handle.focus({ preventScroll: true });
        event.preventDefault();
      });
      frame.addEventListener('pointermove', function (event) {
        if (held) follow(event);
      });
      ['pointerup', 'pointercancel', 'lostpointercapture'].forEach(function (name) {
        frame.addEventListener(name, function () { held = false; });
      });
      handle.addEventListener('keydown', function (event) {
        var step = event.shiftKey ? 10 : 2;
        var moves = { ArrowLeft: -step, ArrowDown: -step, ArrowRight: step, ArrowUp: step, PageDown: -10, PageUp: 10 };
        if (event.key in moves) place(state.split + moves[event.key]);
        else if (event.key === 'Home') place(0);
        else if (event.key === 'End') place(100);
        else return;
        event.preventDefault();
      });
      place(state.split);

      var captions = el('div', { class: 'split-captions' }, caption(left, page, false), caption(right, page, true));
      bound(captions, page);
      return el('div', { class: 'split' }, captions, frame);
    }

    function pressed(nodes, test) {
      Array.prototype.forEach.call(nodes, function (node) {
        node.setAttribute('aria-pressed', String(test(node)));
      });
    }

    function render() {
      var versionsShown = shown();
      if (state.mode === 'slider' && versionsShown.length !== 2) state.mode = 'grid';
      pressed(sessionPills.children, function (pill) { return pill.dataset.session === state.session; });

      chips.replaceChildren();
      list.forEach(function (version) {
        var chip = el('button', { class: 'chip', type: 'button', title: when(version.time, false), 'aria-pressed': String(state.picked.indexOf(version.number) >= 0) },
          el('span', { class: 'number', text: 'V' + version.number }),
          el('span', { text: version.number === 0 ? t.origin : when(version.time, true) }));
        chip.addEventListener('click', function () {
          toggle(version);
          render();
        });
        chips.append(chip);
      });
      allVersions.hidden = list.length < 3;

      pages.replaceChildren();
      order.forEach(function (page) {
        var pill = el('button', { class: 'pill', type: 'button', text: named[page] || page, 'aria-pressed': String(state.pages.indexOf(page) >= 0) });
        pill.addEventListener('click', function () {
          togglePage(page);
          render();
        });
        pages.append(pill);
      });
      allPages.hidden = order.length < 2;

      widths.replaceChildren();
      widthsShown().forEach(function (width) {
        var kind = width && width < 600 ? 'phone' : width && width < 1100 ? 'tablet' : 'desktop';
        var button = el('button', { class: 'segment', type: 'button', title: t[kind] + (width ? ' · ' + width + ' px' : ''), 'aria-pressed': String(width === state.width) }, icon(kind), width ? el('span', { text: String(width) }) : null);
        button.addEventListener('click', function () {
          state.width = width;
          render();
        });
        widths.append(button);
      });
      pressed(modes.children, function (button) { return button.dataset.mode === state.mode; });
      note.textContent = message || (state.mode === 'slider' ? t.hint : '');
      message = '';

      // The page keeps its height while the new screenshots arrive.
      stage.style.minHeight = stage.offsetHeight + 'px';
      stage.replaceChildren();
      state.pages.forEach(function (page) {
        var both = versionsShown.length === 2 && fileOf(versionsShown[0], page) && fileOf(versionsShown[1], page);
        var block = el('section', { class: 'stage-screen' });
        if (state.pages.length > 1 || order.length > 1) block.append(el('h3', { class: 'stage-title', text: named[page] || page }));
        block.append(state.mode === 'slider' && both ? slider(versionsShown[0], versionsShown[1], page) : grid(versionsShown, page));
        stage.append(block);
      });
      var waiting = Array.prototype.filter.call(stage.querySelectorAll('img'), function (img) { return !img.complete; });
      var left = waiting.length;
      var release = function () {
        left -= 1;
        if (left <= 0) stage.style.minHeight = '';
      };
      if (!left) stage.style.minHeight = '';
      waiting.forEach(function (img) {
        img.addEventListener('load', release);
        img.addEventListener('error', release);
      });
      toAddress();
    }

    var opened = fromAddress();
    render();
    if (opened) root.scrollIntoView({ block: 'start' });

    window.addEventListener('hashchange', function () {
      state.picked = [];
      fromAddress();
      render();
    });
    var settle = null;
    window.addEventListener('resize', function () {
      clearTimeout(settle);
      settle = setTimeout(function () {
        if (state.mode === 'grid') render();
      }, 150);
    });
  }

  var root = document.querySelector('[data-viewer]');
  if (root) {
    try {
      viewer(root, JSON.parse(root.dataset.viewer));
    } catch (error) {
      // The plain list of screenshots stays in place of the viewer.
      console.error(error);
    }
  }
})();
