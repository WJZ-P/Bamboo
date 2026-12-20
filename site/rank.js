"use strict";

// Compare what is printed. A tie for first leaves the next result in third place.
// Missing values have no rank and never participate in a comparison.
function performanceRanks(values, better, format) {
  const scores = values.map((value) => (Number.isFinite(value) ? Number(format(value).replaceAll(",", "")) : null));
  return scores.map((score) => {
    if (score === null) return null;
    return (
      1 + scores.filter((other) => other !== null && (better === "lower" ? other < score : other > score)).length
    );
  });
}
