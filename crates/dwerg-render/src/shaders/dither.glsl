float bayer2(vec2 at) {
    vec2 cell = floor(at);
    return fract(cell.x * 0.5 + cell.y * cell.y * 0.75);
}

// A Bayer matrix of 8 by 8, from 0 to 63/64. All of it is exact in a float.
float bayer8(vec2 at) {
    return bayer2(at) + bayer2(at * 0.5) * 0.25 + bayer2(at * 0.25) * 0.0625;
}

// Keep the pattern on the display as the picture moves under it.
float dither() {
    return bayer8(mod(floor(gl_FragCoord.xy), 8.0)) - 0.4921875;
}
