//! The icons of the site: drawn once at the top of each page, used by name.

/// One icon, by its name in the sheet below.
pub(super) fn icon(name: &str) -> String {
    format!("<svg class=\"icon\" aria-hidden=\"true\"><use href=\"#i-{name}\"/></svg>")
}

/// The mark of Serge Code: a prompt on a tile.
pub(super) const LOGO: &str = "<svg class=\"logo\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><rect class=\"logo-tile\" x=\"1\" y=\"1\" width=\"22\" height=\"22\" rx=\"6\"/><path class=\"logo-sign\" d=\"M7.5 8.5l3.8 3.5-3.8 3.5M13 15.5h3.8\"/></svg>";

/// Every icon as a symbol: lines of 1.6 on a square of 24, in the colour of the text around.
pub(super) const SPRITE: &str = concat!(
    "<svg class=\"sprite\" aria-hidden=\"true\"><defs>",
    "<symbol id=\"i-grid\" viewBox=\"0 0 24 24\"><rect x=\"4\" y=\"4\" width=\"6.5\" height=\"6.5\" rx=\"1.5\"/><rect x=\"13.5\" y=\"4\" width=\"6.5\" height=\"6.5\" rx=\"1.5\"/><rect x=\"4\" y=\"13.5\" width=\"6.5\" height=\"6.5\" rx=\"1.5\"/><rect x=\"13.5\" y=\"13.5\" width=\"6.5\" height=\"6.5\" rx=\"1.5\"/></symbol>",
    "<symbol id=\"i-menu\" viewBox=\"0 0 24 24\"><path d=\"M4 7h16M4 12h16M4 17h16\"/></symbol>",
    "<symbol id=\"i-close\" viewBox=\"0 0 24 24\"><path d=\"M6 6l12 12M18 6L6 18\"/></symbol>",
    "<symbol id=\"i-folder\" viewBox=\"0 0 24 24\"><path d=\"M3.5 7.5a2 2 0 0 1 2-2h3.6l2 2.2h7.4a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z\"/></symbol>",
    "<symbol id=\"i-file\" viewBox=\"0 0 24 24\"><path d=\"M7 3.5h6.5L18 8v10.5a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-13a2 2 0 0 1 2-2z\"/><path d=\"M13.5 3.5V8H18M8.5 12.5h6M8.5 16h4\"/></symbol>",
    "<symbol id=\"i-compare\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"5\" width=\"17\" height=\"14\" rx=\"2\"/><path d=\"M12 2.5v19M7 10.5L5.5 12 7 13.5M17 10.5l1.5 1.5-1.5 1.5\"/></symbol>",
    "<symbol id=\"i-columns\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"2\"/><path d=\"M9.2 4.5v15M14.8 4.5v15\"/></symbol>",
    "<symbol id=\"i-slider\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"2\"/><path d=\"M12 2.5v19\"/><path d=\"M8.3 10.2L6.5 12l1.8 1.8M15.7 10.2l1.8 1.8-1.8 1.8\"/></symbol>",
    "<symbol id=\"i-phone\" viewBox=\"0 0 24 24\"><rect x=\"7\" y=\"3\" width=\"10\" height=\"18\" rx=\"2.2\"/><path d=\"M11 17.8h2\"/></symbol>",
    "<symbol id=\"i-tablet\" viewBox=\"0 0 24 24\"><rect x=\"4.5\" y=\"3.5\" width=\"15\" height=\"17\" rx=\"2.2\"/><path d=\"M10.5 17.3h3\"/></symbol>",
    "<symbol id=\"i-desktop\" viewBox=\"0 0 24 24\"><rect x=\"3\" y=\"4.5\" width=\"18\" height=\"11.5\" rx=\"2\"/><path d=\"M9 20h6M12 16v4\"/></symbol>",
    "<symbol id=\"i-expand\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"2\"/><path d=\"M8 12h8M10.2 9.8L8 12l2.2 2.2M13.8 9.8L16 12l-2.2 2.2\"/></symbol>",
    "<symbol id=\"i-layout\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"2\"/><path d=\"M3.5 9h17M9 9v10.5\"/></symbol>",
    "<symbol id=\"i-image\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"2\"/><circle cx=\"8.7\" cy=\"9.5\" r=\"1.4\"/><path d=\"M20.5 15.2l-4.3-4.3-8 8.6\"/></symbol>",
    "<symbol id=\"i-external\" viewBox=\"0 0 24 24\"><path d=\"M8 16L17 7M9.5 7H17v7.5\"/></symbol>",
    "<symbol id=\"i-terminal\" viewBox=\"0 0 24 24\"><rect x=\"3.5\" y=\"4.5\" width=\"17\" height=\"15\" rx=\"2\"/><path d=\"M7.5 9.5l3 2.5-3 2.5M12.5 14.5H16\"/></symbol>",
    "<symbol id=\"i-branch\" viewBox=\"0 0 24 24\"><circle cx=\"7\" cy=\"6\" r=\"2\"/><circle cx=\"7\" cy=\"18\" r=\"2\"/><circle cx=\"17\" cy=\"8.5\" r=\"2\"/><path d=\"M7 8v8M17 10.5c0 3-3 3.5-6 3.7-2 .1-4 .4-4 1.8\"/></symbol>",
    "<symbol id=\"i-chevron\" viewBox=\"0 0 24 24\"><path d=\"M9.5 6.5L15 12l-5.5 5.5\"/></symbol>",
    "<symbol id=\"i-down\" viewBox=\"0 0 24 24\"><path d=\"M6.5 9.5L12 15l5.5-5.5\"/></symbol>",
    "<symbol id=\"i-left\" viewBox=\"0 0 24 24\"><path d=\"M19 12H5M10.5 6.5L5 12l5.5 5.5\"/></symbol>",
    "<symbol id=\"i-right\" viewBox=\"0 0 24 24\"><path d=\"M5 12h14M13.5 6.5L19 12l-5.5 5.5\"/></symbol>",
    "<symbol id=\"i-list\" viewBox=\"0 0 24 24\"><path d=\"M8.5 7h11M8.5 12h11M8.5 17h7M4.5 7h.01M4.5 12h.01M4.5 17h.01\"/></symbol>",
    "<symbol id=\"i-link\" viewBox=\"0 0 24 24\"><path d=\"M10.5 13.5a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1.2 1.2\"/><path d=\"M13.5 10.5a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1.2-1.2\"/></symbol>",
    "<symbol id=\"i-arrows\" viewBox=\"0 0 24 24\"><path d=\"M9 7.5L4.5 12 9 16.5M15 7.5l4.5 4.5-4.5 4.5\"/></symbol>",
    "</defs></svg>"
);
