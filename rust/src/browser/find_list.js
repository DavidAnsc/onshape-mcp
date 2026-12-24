// The part of the page that scrolls through the features, or the instances and mates.
let box = document.querySelector(".os-list-item");
while (box && !["auto", "scroll"].includes(getComputedStyle(box).overflowY)) {
  box = box.parentElement;
}
