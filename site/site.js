// The language menu remembers a choice (head.js reads it), and the first download button
// becomes the visitor's own system's.
(function () {
  document.querySelectorAll("[data-lang]").forEach(function (link) {
    link.addEventListener("click", function () {
      try { localStorage.setItem("cadrs-language", link.dataset.lang); } catch (e) {}
    });
  });
  var menu = document.querySelector(".languages");
  document.addEventListener("click", function (event) {
    if (menu.open && !menu.contains(event.target)) menu.open = false;
  });
  document.addEventListener("keydown", function (event) {
    if (event.key === "Escape" && menu.open) {
      menu.open = false;
      menu.querySelector("summary").focus();
    }
  });

  var agent = navigator.userAgent, os = null;
  if (/Android|iPhone|iPad|iPod/.test(agent) || (/Mac/.test(agent) && navigator.maxTouchPoints > 1)) os = null;
  else if (/Windows/.test(agent)) os = "windows";
  else if (/Mac/.test(agent)) os = "macos";
  else if (/Linux|X11/.test(agent)) os = "linux";
  var mine = os && document.querySelector('[data-os="' + os + '"]');
  if (!mine) return;
  mine.parentElement.classList.add("mine");
  var button = document.querySelector("[data-download]");
  button.href = mine.href;
  button.textContent = button.dataset.label.replace("{os}", mine.querySelector("strong").textContent);
})();
