#version 400 core

uniform sampler2D u_texture;

in vec2 v_uv;
in vec4 v_light;
out vec4 frag_color;

void main() {
    vec4 texel = texture(u_texture, v_uv);
    float shade = 0.25 * v_light.x + 0.75 * v_light.y;
    frag_color = texel * vec4(shade, shade, shade, 1.0);
}
