// Applies the chosen theme before the page is drawn, so it never flashes the wrong colours.
// "gray" (the default), "dark" or "light"; the choice is also kept in settings.json (see app.js).
try {
  const t = localStorage.getItem("theme");
  document.documentElement.dataset.theme = t === "dark" || t === "light" ? t : "gray";
} catch {
  document.documentElement.dataset.theme = "gray";
}
