// The one script of the follow-up site. It writes times in the reader's own
// time, and runs the viewer that compares screenshots: versions side by
// side, or two of them under a divider. No library, nothing loaded.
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
    var versions = data.versions.map(function (version, index) {
      var scenes = {};
      version.files.forEach(function (file) {
        var parts = /^(.+)-(\d+)\.png$/.exec(file);
        var page = parts ? parts[1] : file.replace(/\.png$/, '');
        var width = parts ? Number(parts[2]) : 0;
        scenes[page + '@' + width] = file;
      });
      return {
        key: version.session + '-' + version.set + '-' + version.label.charAt(0),
        number: index + 1,
        session: version.session,
        set: version.set,
        label: version.label,
        time: version.time,
        anchor: version.anchor,
        base: version.base,
        scenes: scenes
      };
    });

    // Pages in the order the project follows them, then the others; the widths each was taken at.
    var declared = {};
    var order = [];
    data.pages.forEach(function (page) {
      declared[page[0]] = page[1];
    });
    var widthsOf = {};
    versions.forEach(function (version) {
      Object.keys(version.scenes).forEach(function (scene) {
        var cut = scene.lastIndexOf('@');
        var page = scene.slice(0, cut);
        var width = Number(scene.slice(cut + 1));
        if (!widthsOf[page]) widthsOf[page] = [];
        if (widthsOf[page].indexOf(width) < 0) widthsOf[page].push(width);
      });
    });
    data.pages.forEach(function (page) {
      if (widthsOf[page[0]] && order.indexOf(page[0]) < 0) order.push(page[0]);
    });
    Object.keys(widthsOf).sort().forEach(function (page) {
      if (order.indexOf(page) < 0) order.push(page);
      widthsOf[page].sort(function (a, b) { return a - b; });
    });

    var groups = [];
    versions.forEach(function (version) {
      var last = groups[groups.length - 1];
      if (last && last.anchor === version.anchor) last.versions.push(version);
      else groups.push({ anchor: version.anchor, session: version.session, set: version.set, time: version.time, versions: [version] });
    });

    var state = { page: order[0], width: 0, mode: 'grid', picked: [], split: 50 };
    // What the last choice has to say, shown once under the versions.
    var message = '';

    function has(version) {
      return Boolean(version.scenes[state.page + '@' + state.width]);
    }
    function byKey(key) {
      for (var i = 0; i < versions.length; i++) if (versions[i].key === key) return versions[i];
      return null;
    }
    function fitWidth(page, wanted) {
      var widths = widthsOf[page] || [0];
      if (widths.indexOf(wanted) >= 0) return wanted;
      // On a small screen the phone's screenshots, else the widest.
      if (!wanted) return window.innerWidth < 700 ? widths[0] : widths[widths.length - 1];
      return widths.reduce(function (best, width) { return Math.abs(width - wanted) < Math.abs(best - wanted) ? width : best; }, widths[0]);
    }

    // What a set compares when it is opened: its before and its after, or,
    // for a set that only has one, the version that came just before it.
    function pickGroup(group) {
      var picked = group.versions.map(function (version) { return version.key; });
      if (picked.length === 1) {
        var index = versions.indexOf(group.versions[0]);
        for (var i = index - 1; i >= 0; i--) {
          if (has(versions[i])) {
            picked.unshift(versions[i].key);
            break;
          }
        }
      }
      state.picked = picked;
      state.mode = picked.length === 2 ? 'slider' : 'grid';
    }

    function fromAddress() {
      var hash = decodeURIComponent(location.hash.slice(1));
      state.width = fitWidth(state.page, state.width);
      var group = null;
      var asked = {};
      if (hash.indexOf('=') > 0) {
        hash.split('&').forEach(function (part) {
          var cut = part.indexOf('=');
          asked[part.slice(0, cut)] = part.slice(cut + 1);
        });
      } else if (hash) {
        group = groups.filter(function (g) { return g.anchor === hash; })[0] || null;
      }
      if (asked.p && widthsOf[asked.p]) state.page = asked.p;
      state.width = fitWidth(state.page, Number(asked.w) || state.width);
      if (asked.v) {
        state.picked = asked.v.split(',').filter(byKey);
        state.mode = asked.m === 'slider' && state.picked.length === 2 ? 'slider' : 'grid';
      }
      if (!asked.v || !state.picked.length) pickGroup(group || groups[groups.length - 1]);
      return group;
    }

    function toAddress() {
      var hash = '#p=' + encodeURIComponent(state.page) + '&w=' + state.width + '&m=' + state.mode + '&v=' + state.picked.map(encodeURIComponent).join(',');
      try {
        history.replaceState(null, '', hash);
      } catch (error) { /* an address that cannot be rewritten changes nothing */ }
    }

    function shown() {
      return versions.filter(function (version) { return state.picked.indexOf(version.key) >= 0; });
    }

    // ----- What is chosen: the page, the width, the view, the versions -----

    var pages = el('div', { class: 'viewer-pages', role: 'tablist', 'aria-label': t.pages });
    order.forEach(function (page) {
      var tab = el('button', { class: 'pill', type: 'button', role: 'tab', text: declared[page] || page });
      tab.addEventListener('click', function () {
        state.page = page;
        state.width = fitWidth(page, state.width);
        render();
      });
      tab.dataset.page = page;
      pages.append(tab);
    });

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
      // The slider compares two versions: the two latest of those shown, or the one shown and the one before it.
      var now = shown();
      var pair = now.slice(-2);
      if (pair.length < 2) {
        var from = pair.length ? versions.indexOf(pair[0]) : versions.length;
        for (var i = from - 1; i >= 0 && pair.length < 2; i--) if (has(versions[i])) pair.unshift(versions[i]);
        for (var j = from + 1; j < versions.length && pair.length < 2; j++) if (has(versions[j])) pair.push(versions[j]);
      }
      if (pair.length < 2) {
        state.mode = 'grid';
        message = t.needTwo;
        return;
      }
      state.picked = pair.map(function (version) { return version.key; });
    }

    var strip = el('div', { class: 'version-strip' });
    var chips = [];
    groups.forEach(function (group) {
      var title = el('div', { class: 'version-title' }, el('span', { text: t.set + ' ' + group.set }));
      if (data.across) title.append(el('code', { text: group.session }));
      title.append(el('span', { class: 'muted', text: when(group.time, true) }));
      var row = el('div', { class: 'version-chips' });
      group.versions.forEach(function (version) {
        var chip = el('button', { class: 'chip', type: 'button' }, el('span', { class: 'number', text: String(version.number) }), el('span', { text: t[version.label] }));
        chip.addEventListener('click', function () {
          toggle(version);
          render();
        });
        chips.push([chip, version]);
        row.append(chip);
      });
      strip.append(el('div', { class: 'version-group', id: group.anchor }, title, row));
    });

    function toggle(version) {
      var at = state.picked.indexOf(version.key);
      if (state.mode === 'slider') {
        // Always two: the new one takes the place of the one chosen first.
        if (at < 0) state.picked = [state.picked[1], version.key];
        else message = t.pickTwo;
        return;
      }
      if (at < 0) state.picked.push(version.key);
      else if (state.picked.length > 1) state.picked.splice(at, 1);
    }

    var counter = el('span', {});
    var all = el('button', { class: 'text-button', type: 'button', text: t.all });
    all.addEventListener('click', function () {
      state.mode = 'grid';
      state.picked = versions.filter(has).map(function (version) { return version.key; });
      render();
    });
    var note = el('p', { class: 'viewer-note', 'aria-live': 'polite' });
    var stage = el('div', { class: 'viewer-stage' });

    root.replaceChildren(
      el('div', { class: 'viewer-bar' }, pages, el('div', { class: 'viewer-tools' }, widths, modes)),
      el('div', { class: 'viewer-versions' }, strip, el('div', { class: 'viewer-actions' }, counter, all)),
      note,
      stage
    );

    // ----- The stage -----

    function caption(version, right) {
      var file = version.scenes[state.page + '@' + state.width];
      var details = t.set.toLowerCase() + ' ' + version.set + ' · ' + when(version.time, true);
      var line = el('div', { class: 'pane-caption' + (right ? ' is-right' : '') },
        el('span', { class: 'number', text: String(version.number) }),
        el('strong', { text: t[version.label] }),
        el('span', { class: 'muted', text: details }));
      if (file) {
        line.append(el('a', { class: 'icon-button', href: version.base + encodeURIComponent(file), target: '_blank', rel: 'noopener', title: t.open, 'aria-label': t.open }, icon('external')));
      }
      return line;
    }

    function image(version, extra) {
      var file = version.scenes[state.page + '@' + state.width];
      var img = el('img', { src: version.base + encodeURIComponent(file), alt: version.number + ' · ' + t[version.label], draggable: 'false', decoding: 'async', class: extra || '' });
      return img;
    }

    // The width a screenshot was taken at is the widest it is drawn.
    function bound(node) {
      if (state.width) node.style.maxWidth = state.width + 'px';
    }

    function grid(list) {
      var panes = el('div', { class: 'panes' });
      var room = stage.clientWidth || root.clientWidth || 800;
      var least = window.innerWidth < 700 ? 150 : 260;
      var columns = Math.max(1, Math.min(list.length, Math.floor((room + 16) / (least + 16))));
      panes.style.setProperty('--columns', String(columns));
      list.forEach(function (version) {
        var shot = el('div', { class: 'pane-shot' });
        if (has(version)) {
          shot.append(image(version));
          bound(shot);
        } else {
          shot.append(el('div', { class: 'pane-missing', text: t.missing }));
        }
        var pane = el('figure', { class: 'pane' }, caption(version, false), shot);
        panes.append(pane);
      });
      return panes;
    }

    function slider(left, right) {
      var frame = el('div', { class: 'split-frame' }, image(right, 'is-right'), image(left, 'is-left'));
      var handle = el('div', { class: 'split-handle', role: 'slider', tabindex: '0', 'aria-label': t.divider, 'aria-valuemin': '0', 'aria-valuemax': '100' }, el('span', { class: 'split-grip' }, icon('arrows')));
      frame.append(handle);
      bound(frame);

      function place(value) {
        state.split = Math.max(0, Math.min(100, value));
        frame.style.setProperty('--split', state.split + '%');
        handle.setAttribute('aria-valuenow', String(Math.round(state.split)));
        handle.setAttribute('aria-valuetext', left.number + ' · ' + Math.round(state.split) + ' % / ' + right.number + ' · ' + Math.round(100 - state.split) + ' %');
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

      var captions = el('div', { class: 'split-captions' }, caption(left, false), caption(right, true));
      bound(captions);
      return el('div', { class: 'split' }, captions, frame);
    }

    function render() {
      var list = shown();
      if (state.mode === 'slider' && (list.length !== 2 || !has(list[0]) || !has(list[1]))) {
        // Two versions that both show this page, or the slider has nothing to slide over.
        if (list.length !== 2) state.mode = 'grid';
      }
      pages.querySelectorAll('.pill').forEach(function (tab) {
        tab.setAttribute('aria-selected', String(tab.dataset.page === state.page));
      });
      widths.replaceChildren();
      (widthsOf[state.page] || []).forEach(function (width) {
        var kind = width && width < 600 ? 'phone' : width && width < 1100 ? 'tablet' : 'desktop';
        var button = el('button', { class: 'segment', type: 'button', title: t[kind] + (width ? ' · ' + width + ' px' : ''), 'aria-pressed': String(width === state.width) }, icon(kind), width ? el('span', { text: String(width) }) : null);
        button.addEventListener('click', function () {
          state.width = width;
          render();
        });
        widths.append(button);
      });
      modes.querySelectorAll('.segment').forEach(function (button) {
        button.setAttribute('aria-pressed', String(button.dataset.mode === state.mode));
      });
      chips.forEach(function (pair) {
        pair[0].setAttribute('aria-pressed', String(state.picked.indexOf(pair[1].key) >= 0));
        pair[0].classList.toggle('is-missing', !has(pair[1]));
      });
      counter.textContent = list.length + ' / ' + versions.length + ' ' + t.shown;
      note.textContent = message || (state.mode === 'slider' ? t.hint : '');
      message = '';

      // The page keeps its height while the new screenshots arrive.
      stage.style.minHeight = stage.offsetHeight + 'px';
      var both = list.length === 2 && has(list[0]) && has(list[1]);
      stage.replaceChildren(state.mode === 'slider' && both ? slider(list[0], list[1]) : grid(list));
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
    var first = strip.querySelector('.chip[aria-pressed="true"]');
    if (first) strip.scrollLeft = Math.max(0, first.offsetLeft - strip.offsetLeft - 40);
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
