// Gemeinsamer Vorspann aller Szenen. Koordinaten p: Mitte 0, Höhe -0.5..0.5, y nach oben.
cbuffer S : register(b0) { float2 groesse; float zeit; float modus; float2 maus; float fortschritt; float seiten; float4 ausschnitt; };
// ausschnitt: welchen Teil der Szene dieser Monitor zeigt (links, oben, Breite, Höhe). Nur für die Einstiegspunkte wichtig.

struct Teil {
    float2 ort;      // Lage in p-Koordinaten
    float groesse;   // Radius
    float2 strecke;  // Richtung und Länge, um die das Teilchen gestreckt wird
    float3 farbe;
    float deckung;   // 0 = leuchtet (additiv), 1 = deckend
    float form;      // 0 = weicher Schein, 1 = Scheibe, 2 = Ring, 3 = Blütenblatt, ab 33 = Buchstabe mit diesem ASCII-Code
};

static const float PI = 3.14159265;
static const float TAU = 6.28318531;

float zufall(float2 v) { float3 q = frac(v.xyx * float3(.1031, .1030, .0973)); q += dot(q, q.yzx + 33.33); return frac((q.x + q.y) * q.z); }
float2 zufall2(float2 v) { float3 q = frac(v.xyx * float3(.1031, .1030, .0973)); q += dot(q, q.yzx + 33.33); return frac((q.xx + q.yz) * q.zy); }
float4 zufall4(uint n) {
    uint4 v = n * uint4(1664525u, 22695477u, 1103515245u, 214013u) + uint4(1013904223u, 1u, 12345u, 2531011u);
    v ^= v >> 16; v *= 0x7feb352du; v ^= v >> 15; v *= 0x846ca68bu; v ^= v >> 16;
    return (v & 0xffffffu) / 16777216.0;
}
// Teilchen auf schmalen Monitoren ausdünnen, damit es überall gleich dicht wirkt.
bool zuviel(uint id) { return frac(id * .61803) > seiten / 2.4; }
float rauschen(float2 v) {
    float2 i = floor(v), f = frac(v); f = f * f * (3 - 2 * f);
    return lerp(lerp(zufall(i), zufall(i + float2(1, 0)), f.x), lerp(zufall(i + float2(0, 1)), zufall(i + 1), f.x), f.y);
}
float wolken(float2 v, int stufen) {
    float s = 0, a = .5;
    for (int i = 0; i < stufen; i++) { s += a * rauschen(v); v = mul(v, float2x2(1.6, 1.2, -1.2, 1.6)) + 17.3; a *= .5; }
    return s;
}
float2 drehen(float2 v, float w) { float s, c; sincos(w, s, c); return float2(c * v.x - s * v.y, s * v.x + c * v.y); }
float3 rgb(uint h) { return float3((h >> 16) & 255, (h >> 8) & 255, h & 255) / 255.0; }
// Funkelnde Sterne; `dichte` 0..1
float sterne(float2 v, float raster, float dichte) {
    float2 z = v * raster, i = floor(z), r = zufall2(i);
    if (zufall(i + 7.7) > dichte) return 0;
    float d = length(frac(z) - .2 - .6 * r) / raster * groesse.y;
    float hell = pow(zufall(i + 3.1), 4) + .15;
    return hell * exp(-d * d * .55) * (.7 + .3 * sin(zeit * (.5 + 2 * r.x) + TAU * r.y));
}

// Schrift: ASCII 33..126 als Abstandsfeld. f = Lage in der Zelle (0..1, y nach unten, Zelle halb so breit wie hoch),
// w = Größe eines Bildpunkts, gemessen in Zellenhöhen.
Texture2D<float> schriftbild : register(t0);
SamplerState glatt : register(s0);
float schriftabstand(float2 f, uint c) {
    if (c < 33 || c > 126 || any(f < 0) || any(f > 1)) return -.0625;
    f = clamp(f, float2(.008, .004), float2(.992, .996));
    return (schriftbild.SampleLevel(glatt, (float2((c - 32) % 16, (c - 32) / 16) + f) / float2(16, 6), 0) - .5) * .125;
}
float schrift(float2 f, uint c, float w) { return saturate(schriftabstand(f, c) / clamp(w, 1e-5, .11) + .5); }
// Farben für `buchstabe(zeile, spalte)`: Zeichen in den unteren 8 Bit, Art darüber.
float3 syntax(uint b) {
    uint k = b >> 8;
    return k == 1 ? rgb(0xbb9af7) : k == 2 ? rgb(0x9ece6a) : k == 3 ? rgb(0xff9e64) : k == 4 ? rgb(0x6b76a8) : k == 5 ? rgb(0x7aa2f7) : k == 6 ? rgb(0x89ddff) : k == 7 ? rgb(0x2ac3de) : rgb(0xc0caf5);
}

// Farben und Figuren der Claude-Szenen
static const float3 TON = float3(.851, .467, .341), CREME = float3(.941, .933, .902), NACHT = float3(.122, .118, .114);
// Abstand zum Funken mit Radius 1: zwölf von Hand verschieden lange Strahlen.
float funke(float2 q) {
    float w = atan2(q.y, q.x) / TAU * 12, d = 9;
    [unroll] for (int k = -1; k <= 1; k++) {
        float i = floor(w + .5) + k; float n = i - 12 * floor(i / 12);
        float a = (i + (zufall(float2(n, 7)) - .5) * .42) * TAU / 12, l = .84 + .16 * zufall(float2(n, 3));
        float2 r = float2(cos(a), sin(a)); float t = clamp(dot(q, r), 0, l - .07);
        d = min(d, length(q - r * t) - lerp(.062, .078, t));
    }
    return d;
}
float kasten(float2 q, float2 mitte, float2 halb) { q = abs(q - mitte) - halb; return max(q.x, q.y); }
// Clawd, das Pixeltierchen: etwa 11 breit, 7 hoch, Mitte 0. w = Bildpunkt in dieser Einheit; gibt Farbe und Deckung.
float4 clawd(float2 q, float w, float gehen, float winken, float zu) {
    if (abs(q.x) > 7 || abs(q.y) > 5) return 0;
    float d = kasten(q, float2(0, 1), float2(4, 2.5));
    d = min(d, kasten(q, float2(-4.7, .6), float2(.8, .7)));
    d = min(d, kasten(q, float2(4.7, .6 + 1.4 * winken), float2(.8, .7)));
    [unroll] for (int i = 0; i < 4; i++) {
        float hoch = .7 * saturate(sin(gehen + i * PI * 1.5));
        d = min(d, kasten(q, float2(i < 2 ? -3.1 + i * 1.6 : 1.5 + (i - 2) * 1.6, -2.2 + hoch * .5), float2(.5, .9 - hoch * .5)));
    }
    float3 c = TON * (.93 + .10 * smoothstep(-2, 3.5, q.y));
    float auge = kasten(float2(abs(q.x), q.y), float2(2.3, 1.7), float2(.42, lerp(.85, .14, zu)));
    c = lerp(c, float3(.09, .07, .06), smoothstep(w, -w, auge));
    return float4(c, smoothstep(w, -w, d));
}

float maske(float2 uv) {
    if (modus < .5) return 1;
    if (modus < 1.5) return fortschritt;
    float d, seiten1 = seiten * ausschnitt.z / ausschnitt.w;
    if (modus < 2.5) d = (uv.x + (1 - uv.y) * .35) / 1.35;
    else d = length((uv - .5) * float2(seiten1, 1)) / length(float2(seiten1, 1) * .5);
    return saturate((fortschritt * 1.05 - d) / .05);
}
