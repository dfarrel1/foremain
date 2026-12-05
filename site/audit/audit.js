// Who is in the pictures: the same scenes, drawn with another character.
// The choice is kept in this browser only.
(function () {
  "use strict";
  var buttons = document.querySelectorAll("#cast button[data-who]");
  function show(who) {
    document.querySelectorAll("img[data-scene]").forEach(function (i) {
      i.src = "scenes/" + who + "/" + i.dataset.scene + ".webp";
    });
    buttons.forEach(function (b) {
      var on = b.dataset.who === who;
      b.setAttribute("aria-pressed", String(on));
      b.classList.toggle("primary", on);
    });
    try { localStorage.setItem("audit-character", who); } catch (e) { /* private mode */ }
  }
  buttons.forEach(function (b) {
    b.addEventListener("click", function () { show(b.dataset.who); });
  });
  var saved = null;
  try { saved = localStorage.getItem("audit-character"); } catch (e) { /* private mode */ }
  if (saved && document.querySelector('#cast button[data-who="' + saved + '"]')) show(saved);
})();
