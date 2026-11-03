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

// The colour every opaque part of the surface is drawn in, keeping its shape.
uniform vec3 foreground;

void main() {
    float coverage = texture2D(tex, v_coords).a * alpha;
    gl_FragColor = vec4(foreground * coverage, coverage);
}
