// Runs in every page of the guide view, before the page's own scripts.
//
// A phone page may move its search box to the top as soon as it takes the keyboard (Google does), and put
// suggestions where the box was. The second press of a double click would then choose one of those. Such a
// press is dropped: it follows a press on a text field within a double click's time, at the same place, and
// that place is no longer in the field that has the keyboard.
(() => {
    const TIME = 500, NEAR = 8;
    const editable = e => e instanceof Element && e.closest('input, textarea, [contenteditable=""], [contenteditable="true"]');
    let first = null, dropping = false;
    const moved = e => {
        const field = editable(document.activeElement);
        if (!field) return false;
        const r = field.getBoundingClientRect();
        return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    const drop = e => { e.preventDefault(); e.stopImmediatePropagation(); };
    addEventListener('pointerdown', e => {
        const again = first && e.timeStamp - first.time < TIME
            && Math.hypot(e.clientX - first.x, e.clientY - first.y) < NEAR;
        dropping = !!again && moved(e);
        if (dropping) drop(e);
        else first = editable(e.target) ? { time: e.timeStamp, x: e.clientX, y: e.clientY } : null;
    }, true);
    for (const type of ['mousedown', 'pointerup', 'mouseup', 'click', 'dblclick'])
        // a click without a press (detail 0) is not the mouse's: Enter in a form clicks its submit button
        addEventListener(type, e => { if (dropping && !(type === 'click' && e.detail === 0)) drop(e); }, true);
    addEventListener('keydown', () => { dropping = false; first = null; }, true);
})();
