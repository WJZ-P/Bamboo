// 先定语言再画页面：网址里的 ?lang=、上次手动选的、浏览器语言，依次往下找。
(function () {
  var root = document.documentElement;
  var pick = null;
  try { pick = new URLSearchParams(location.search).get("lang") || localStorage.getItem("bamboo-lang"); } catch (e) {}
  if (!pick) {
    var list = navigator.languages || [navigator.language || ""];
    for (var i = 0; i < list.length && !pick; i++) if (/^(zh|en)/i.test(list[i])) pick = list[i];
  }
  root.lang = /^zh/i.test(pick || "en") ? "zh-CN" : "en";
  root.classList.add("js");
})();
