struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) mask: f32,
    @location(2) cavity: f32,
    @location(3) tint: vec3f,
    @location(4) key: vec3f,
}

@vertex fn vertex(
    @location(0) point: vec3f, @location(1) normal: vec3f,
    @location(2) mask: f32, @location(3) cavity: f32,
    @location(4) right: vec3f, @location(5) up: vec3f,
    @location(8) tint: vec3f, @location(9) settings: vec4f,
    @location(6) forward: vec3f, @location(7) scale: f32,
) -> Vertex {
    let basis = transpose(mat3x3f(right, up, forward));
    let p = basis * point;
    return Vertex(vec4f(p.xy * scale, 0.5 - p.z*settings.w, 1.),basis * normal,mask,cavity,tint,settings.xyz);
}

@fragment fn fragment(v: Vertex) -> @location(0) vec4f {
    let n = normalize(v.normal);
    let key = normalize(v.key);
    let fill = normalize(vec3f(0.68,0.12,0.7));
    let rim = normalize(vec3f(0.56,0.52,-0.65));
    let wrap = max(0.,(dot(n,key)+0.16)/1.16);
    let light = vec3f(0.104,0.114,0.15) * (1.+0.48*n.y)
        + wrap * vec3f(0.81,0.765,0.705)
        + max(dot(n,fill),0.)*vec3f(0.105,0.14,0.17);
    let gloss = pow(max(dot(normalize(key+vec3f(0,0,1)),n),0.),23.);
    let clay = mix(v.tint,vec3f(0.09,0.14,0.235),v.mask);
    let color = (clay*light + 0.083*gloss + vec3f(0.38,0.45,0.51)*pow(max(dot(n,rim),0.),2.))
        * clamp(1.-v.cavity,0.38,1.07);
    return vec4f(color,1.);
}
