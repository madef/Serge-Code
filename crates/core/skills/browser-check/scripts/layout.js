// Measures the page that is open and reports layout defects a text snapshot
// cannot show: texts that overlap, content wider than the window, cut text.
// Run with: playwright-cli --raw eval "$(cat <this file>)"
(() => {
  const width = window.innerWidth;
  const found = [];
  const shown = (el) => {
    const style = getComputedStyle(el);
    const box = el.getBoundingClientRect();
    return style.visibility !== 'hidden' && style.display !== 'none' && parseFloat(style.opacity) > 0 && box.width > 0 && box.height > 0;
  };
  const name = (el) => {
    const text = (el.innerText || el.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 40);
    return `<${el.tagName.toLowerCase()}${el.id ? '#' + el.id : ''}> "${text}"`;
  };
  const page = document.documentElement.scrollWidth;
  if (page > width + 1) found.push(`horizontal scroll: the page is ${page}px wide in a ${width}px window`);

  const lines = [];
  for (const el of document.body.querySelectorAll('*')) {
    if (!shown(el)) continue;
    const box = el.getBoundingClientRect();
    if (box.right > width + 1 || box.left < -1) {
      found.push(`outside the window: ${name(el)} spans ${Math.round(box.left)} to ${Math.round(box.right)}px, the window is ${width}px wide`);
    }
    const style = getComputedStyle(el);
    if ((style.overflowX === 'hidden' || style.textOverflow === 'ellipsis') && el.scrollWidth > el.clientWidth + 1) {
      found.push(`cut text: ${name(el)} needs ${el.scrollWidth}px and has ${el.clientWidth}px`);
    }
    for (const node of el.childNodes) {
      if (node.nodeType !== Node.TEXT_NODE || !node.textContent.trim()) continue;
      const range = document.createRange();
      range.selectNode(node);
      for (const rect of range.getClientRects()) {
        if (rect.width > 1 && rect.height > 1 && lines.length < 3000) lines.push({ el, rect });
      }
    }
  }
  const seen = new Set();
  for (let i = 0; i < lines.length; i++) {
    for (let j = i + 1; j < lines.length; j++) {
      const a = lines[i], b = lines[j];
      if (a.el === b.el) continue;
      const w = Math.min(a.rect.right, b.rect.right) - Math.max(a.rect.left, b.rect.left);
      const h = Math.min(a.rect.bottom, b.rect.bottom) - Math.max(a.rect.top, b.rect.top);
      // Lines of tight text touch by a pixel or two: only a real overlap counts.
      if (w < 2 || h < 0.3 * Math.min(a.rect.height, b.rect.height)) continue;
      const key = `${name(a.el)} / ${name(b.el)}`;
      if (seen.has(key)) continue;
      seen.add(key);
      found.push(`texts overlap: ${name(a.el)} and ${name(b.el)}, by ${Math.round(w)}x${Math.round(h)}px`);
    }
  }
  return found.length ? found.slice(0, 40) : ['no layout defect measured: no overlapping text, nothing outside the window, no cut text'];
})()
