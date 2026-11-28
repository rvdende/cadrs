// In the page's head, before it draws (build.py fills in LANGUAGES and PAGE).
// An address the app had while it was the whole site (/?quick-start) goes to the app. A visitor
// at the root goes to the language they chose from the menu, else to their browser's first
// language that the site has; a page in a language's own folder stays as it is.
(function () {
  var query = new URLSearchParams(location.search);
  if (PAGE !== "en") return;
  if (query.has("quick-start") || query.has("webgl2")) {
    return location.replace("app/" + location.search + location.hash);
  }
  var languages = LANGUAGES, want = null;
  try { want = localStorage.getItem("cadrs-language"); } catch (e) {}
  if (!want) {
    (navigator.languages || [navigator.language || ""]).some(function (tag) {
      var lower = tag.toLowerCase();
      want = languages.filter(function (l) { return l.toLowerCase() === lower; })[0]
        || languages.filter(function (l) { return l.toLowerCase().split("-")[0] === lower.split("-")[0]; })[0];
      return want;
    });
  }
  if (want && want !== "en" && languages.indexOf(want) >= 0) {
    location.replace(want + "/" + location.hash);
  }
})();
