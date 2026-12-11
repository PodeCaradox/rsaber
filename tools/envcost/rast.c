// Fragment counter for the environment cost estimate (one eye).
// stdin: int32 n, then n records {float v[9] (camera space: x right, y up, z forward), int32 blended, int32 cat, float weight}
// stdout: per category: opaque fragments (all), opaque visible (front-to-back with early z), blended (depth-tested), weighted cost.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

#define W 256
#define H 256
#define NCAT 16
#define NEAR 0.05f

typedef struct { float v[9]; int blended, cat; float weight; } Tri;

static float depth[W * H];
static int owner_cat[W * H];
static float owner_w[W * H];
static double frag_all[NCAT], frag_vis[NCAT], frag_blend[NCAT], cost[NCAT];
static float f; static int cullmode;

static void raster(const float *a, const float *b, const float *c, const Tri *t, int pass) {
    float p[3][3]; const float *v[3] = {a, b, c};
    for (int i = 0; i < 3; i++) {
        p[i][0] = (v[i][0] / v[i][2] * f * 0.5f + 0.5f) * W;
        p[i][1] = (v[i][1] / v[i][2] * f * 0.5f + 0.5f) * H;
        p[i][2] = v[i][2];
    }
    float minx = fminf(p[0][0], fminf(p[1][0], p[2][0])), maxx = fmaxf(p[0][0], fmaxf(p[1][0], p[2][0]));
    float miny = fminf(p[0][1], fminf(p[1][1], p[2][1])), maxy = fmaxf(p[0][1], fmaxf(p[1][1], p[2][1]));
    int x0 = (int)fmaxf(0, floorf(minx)), x1 = (int)fminf(W - 1, ceilf(maxx));
    int y0 = (int)fmaxf(0, floorf(miny)), y1 = (int)fminf(H - 1, ceilf(maxy));
    float area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if (fabsf(area) < 1e-9f) return;
    if (cullmode && t->blended == 2 && area > 0) return;
    for (int y = y0; y <= y1; y++) for (int x = x0; x <= x1; x++) {
        float px = x + 0.5f, py = y + 0.5f;
        float w0 = (p[1][0] - px) * (p[2][1] - py) - (p[2][0] - px) * (p[1][1] - py);
        float w1 = (p[2][0] - px) * (p[0][1] - py) - (p[0][0] - px) * (p[2][1] - py);
        float w2 = area - w0 - w1;
        if (area > 0 ? (w0 < 0 || w1 < 0 || w2 < 0) : (w0 > 0 || w1 > 0 || w2 > 0)) continue;
        w0 /= area; w1 /= area; w2 /= area;
        // perspective-correct depth
        float iz = w0 / p[0][2] + w1 / p[1][2] + w2 / p[2][2];
        float z = 1.0f / iz;
        int i = y * W + x;
        if (pass == 0) {
            frag_all[t->cat] += 1;
            if (z < depth[i]) { depth[i] = z; owner_cat[i] = t->cat; owner_w[i] = t->weight; }
        } else if (z <= depth[i] * 1.0001f) {
            frag_blend[t->cat] += 1; cost[t->cat] += t->weight;
        }
    }
}

static void clip_raster(const Tri *t, int pass) {
    const float *v[3] = {t->v, t->v + 3, t->v + 6};
    float out[4][3]; int n = 0;
    for (int i = 0; i < 3; i++) {
        const float *a = v[i], *b = v[(i + 1) % 3];
        int ain = a[2] >= NEAR, bin = b[2] >= NEAR;
        if (ain) { memcpy(out[n++], a, 12); }
        if (ain != bin) {
            float s = (NEAR - a[2]) / (b[2] - a[2]);
            for (int k = 0; k < 3; k++) out[n][k] = a[k] + (b[k] - a[k]) * s;
            n++;
        }
    }
    for (int i = 1; i + 1 < n; i++) raster(out[0], out[i], out[i + 1], t, pass);
}

int main(int argc, char **argv) {
    float fov = argc > 1 ? atof(argv[1]) : 100.0f;
    cullmode = argc > 2 ? atoi(argv[2]) : 0;
    f = 1.0f / tanf(fov * 0.5f * 3.14159265f / 180.0f);
    int n; if (fread(&n, 4, 1, stdin) != 1) return 1;
    Tri *tris = malloc(sizeof(Tri) * (size_t)(n > 0 ? n : 1));
    if (fread(tris, sizeof(Tri), n, stdin) != (size_t)n) return 1;
    for (int i = 0; i < W * H; i++) { depth[i] = 1e30f; owner_cat[i] = -1; }
    for (int i = 0; i < n; i++) if (tris[i].blended != 1) clip_raster(&tris[i], 0);
    for (int i = 0; i < W * H; i++) if (owner_cat[i] >= 0) { frag_vis[owner_cat[i]] += 1; cost[owner_cat[i]] += owner_w[i]; }
    for (int i = 0; i < n; i++) if (tris[i].blended == 1) clip_raster(&tris[i], 1);
    for (int c = 0; c < NCAT; c++)
        printf("%d %.4f %.4f %.4f %.4f\n", c, frag_all[c] / (W * H), frag_vis[c] / (W * H), frag_blend[c] / (W * H), cost[c] / (W * H));
    return 0;
}
