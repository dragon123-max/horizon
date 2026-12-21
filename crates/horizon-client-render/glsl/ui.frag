#version 400 core

uniform sampler2D u_texture;
uniform bool u_textured;

in vec2 v_uv;
in vec4 v_color;
out vec4 frag_color;

void main() {
    vec4 texel = u_textured ? texture(u_texture, v_uv) : vec4(1.0);
    frag_color = texel * v_color;
}
