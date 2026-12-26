/* A game by SDL 2: a window that is fullscreen and back with F, or from the start with the argument "full". Every other pixel
 * is white, so that a picture which was made larger or smaller is a grey one. It says how much it draws. */
#include <SDL2/SDL.h>
#include <stdio.h>

static void draw(SDL_Window *window) {
    static int width, height;
    SDL_Surface *surface = SDL_GetWindowSurface(window);
    if (!surface) return;
    for (int y = 0; y < surface->h; y++) {
        Uint32 *row = (Uint32 *)((Uint8 *)surface->pixels + y * surface->pitch);
        for (int x = 0; x < surface->w; x++) row[x] = (x + y) % 2 ? 0xffffffff : 0xff000000;
    }
    SDL_UpdateWindowSurface(window);
    if (surface->w != width || surface->h != height) printf("draws %dx%d\n", width = surface->w, height = surface->h);
}

int main(int count, char **arguments) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (SDL_Init(SDL_INIT_VIDEO)) return 1;
    int full = count > 1;
    Uint32 flags = SDL_WINDOW_RESIZABLE | (full ? SDL_WINDOW_FULLSCREEN_DESKTOP : 0);
    SDL_Window *window = SDL_CreateWindow("ready", SDL_WINDOWPOS_UNDEFINED, SDL_WINDOWPOS_UNDEFINED, 320, 240, flags);
    for (;;) {
        SDL_Event event;
        while (SDL_PollEvent(&event)) {
            if (event.type == SDL_QUIT) return 0;
            if (event.type == SDL_KEYDOWN && event.key.keysym.sym == SDLK_f && !event.key.repeat)
                SDL_SetWindowFullscreen(window, (full = !full) ? SDL_WINDOW_FULLSCREEN_DESKTOP : 0);
        }
        draw(window);
        SDL_Delay(16);
    }
}
