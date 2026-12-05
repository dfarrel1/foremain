// Who is in the pictures: the same scenes, drawn with another character.
// The choice is kept in this browser only.
(function () {
  "use strict";
  function show(who) {
    document.querySelectorAll("img[data-scene]").forEach(function (i) {
      i.src = "scenes/" + who + "/" + i.dataset.scene + ".webp";
    });
    document.querySelectorAll(".cast button").forEach(function (b) {
      b.setAttribute("aria-pressed", String(b.dataset.who === who));
    });
    try { localStorage.setItem("audit-character", who); } catch (e) { /* private mode */ }
  }
  document.querySelectorAll(".cast button").forEach(function (b) {
    b.addEventListener("click", function () { show(b.dataset.who); });
  });
  var saved = null;
  try { saved = localStorage.getItem("audit-character"); } catch (e) { /* private mode */ }
  if (saved && document.querySelector('.cast button[data-who="' + saved + '"]')) show(saved);
})();
