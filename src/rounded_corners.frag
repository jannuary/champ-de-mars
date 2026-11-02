#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

// Turns texture coordinates into pixels relative to where the element is drawn.
uniform vec4 texture_to_pixels;
// The window's rectangle in those same pixels: x, y, width, height.
uniform vec4 window_rectangle;
uniform float corner_radius;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

// How much of the pixel at this point lies inside a squircle corner,
// the curve x^4 + y^4 = r^4, smoothed over about one pixel.
float corner_coverage(vec2 point) {
    vec2 window_start = window_rectangle.xy;
    vec2 window_end = window_rectangle.xy + window_rectangle.zw;
    if (any(lessThan(point, window_start)) || any(greaterThan(point, window_end))) {
        return 1.0;
    }

    vec2 straight_start = window_start + corner_radius;
    vec2 straight_end = window_end - corner_radius;
    vec2 into_corner = max(straight_start - point, point - straight_end);
    if (into_corner.x <= 0.0 || into_corner.y <= 0.0) {
        return 1.0;
    }

    vec2 relative = into_corner / corner_radius;
    float squircle = pow(pow(relative.x, 4.0) + pow(relative.y, 4.0), 0.25);
    return clamp((1.0 - squircle) * corner_radius + 0.5, 0.0, 1.0);
}

void main() {
    vec4 color = texture2D(tex, v_coords);

#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0) * alpha;
#else
    color = color * alpha;
#endif

    vec2 point = v_coords * texture_to_pixels.xy + texture_to_pixels.zw;
    color = color * corner_coverage(point);

#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif

    gl_FragColor = color;
}
