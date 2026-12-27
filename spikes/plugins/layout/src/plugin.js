// Alternate the axis at each level, keeping the oldest half on the left or top.
// Zero is a placeholder for a window whose ID the plugin cannot know yet.
function tree(ids, axis = 0) {
    if (ids.length < 2) return ids[0] ?? null;
    const k = Math.ceil(ids.length / 2);
    return [axis, k / ids.length, tree(ids.slice(0, k), 1 - axis), tree(ids.slice(k), 1 - axis)];
}
function answer(input) {
    const {serial, ids, method} = JSON.parse(input);
    return JSON.stringify({
        serial, tree: tree(ids),
        next: method && ids.length < 64 ? tree(ids.concat(0)) : null,
        close: method === 2 ? ids.map(id => tree(ids.filter(other => other !== id))) : []
    });
}
