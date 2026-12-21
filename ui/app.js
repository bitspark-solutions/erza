// Erza UI — animation slot registry.
// Slots are defined in animations.json; each entry may carry an image src
// (loop for GIFs) or be null to reserve a placeholder. Add new animations
// by appending entries here.

const SLOTS_URL = "animations.json";

async function loadSlots() {
  const res = await fetch(SLOTS_URL);
  return res.json();
}

async function render() {
  const data = await loadSlots();
  const host = document.getElementById("erza-animations");
  for (const slot of data.slots || []) {
    const el = document.createElement("div");
    el.className = "slot";
    el.dataset.slot = slot.name;
    if (slot.src) {
      const img = document.createElement("img");
      img.src = slot.src;
      img.alt = slot.name;
      if (slot.loop) img.setAttribute("loop", "");
      el.appendChild(img);
    } else {
      el.textContent = slot.name;
    }
    host.appendChild(el);
  }
}

render();
