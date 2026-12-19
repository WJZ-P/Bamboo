"use strict";

(() => {
  const query = document.getElementById("catalog-search");
  const category = document.getElementById("catalog-kind");
  const platform = document.getElementById("catalog-platform");
  const count = document.getElementById("catalog-count");
  const empty = document.getElementById("catalog-empty");
  const cards = [...document.querySelectorAll(".catalog-card")];
  const normalize = s => s.toLowerCase().replace(/[\s_-]/g, "");
  // textContent also indexes labels in the other language. Skip repeated installation text.
  const entries = cards.map(card => ({
    card,
    terms: normalize([...card.children].filter(node => !node.matches(".catalog-foot"))
      .map(node => node.textContent).join(" ")),
  }));

  function filter() {
    const term = normalize(query.value);
    let visible = 0;
    for (const { card, terms } of entries) {
      card.hidden = !terms.includes(term) ||
        (category.value !== "" && category.value !== card.dataset.kind) ||
        (platform.value !== "" && platform.value !== card.dataset.platform);
      if (!card.hidden) visible++;
    }
    empty.hidden = visible > 0;
    count.textContent = `${visible} / ${entries.length}`;
  }

  function reset() {
    query.value = category.value = platform.value = "";
    filter();
  }

  function reveal() {
    const target = document.getElementById(location.hash.slice(1));
    if (target?.matches(".catalog-card") && target.hidden) {
      reset();
      target.scrollIntoView();
    }
  }

  query.addEventListener("input", filter);
  category.addEventListener("change", filter);
  platform.addEventListener("change", filter);
  document.getElementById("catalog-reset").addEventListener("click", () => {
    reset();
    query.focus();
  });
  addEventListener("hashchange", reveal);
  filter();
  reveal();
})();
