#version 400 core

uniform sampler2D u_texture;

in vec2 v_uv;
in float v_diffuse;
out vec4 frag_color;

void main() {
    frag_color = texture(u_texture, v_uv) * vec4(v_diffuse, v_diffuse, v_diffuse, 1.0);
}
