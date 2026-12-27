// Alternate columns and rows, giving each window the same share of the work area.
function layout(count) {
    function split(start, size, axis) {
        if (size === 1) return start;
        const left = Math.ceil(size / 2);
        return [axis, left / size,
            split(start, left, 1 - axis),
            split(start + left, size - left, 1 - axis)];
    }
    return split(1, count, 0);
}
