struct Light {
    vp: mat4x4f,
    direction: vec4f,
    flux: vec4f,
    params: vec4f,
}
struct Globals {
    vp: mat4x4f,
    eye: vec4f,
    sky: vec4f,
    ground: vec4f,
    options: vec4f,
    lights: array<Light,4>,
}
struct Material {
    finish: vec4f,
    optical: vec4f,
    fiber: vec4f,
}
@group(0) @binding(0) var<uniform> scene: Globals;
@group(0) @binding(1) var depths: texture_depth_2d_array;
@group(1) @binding(0) var<uniform> mat: Material;
@group(1) @binding(1) var repeatSampler: sampler;
@group(1) @binding(2) var baseMap: texture_2d<f32>;
@group(1) @binding(3) var normalMap: texture_2d<f32>;
@group(1) @binding(4) var ormMap: texture_2d<f32>;
@group(1) @binding(5) var specularMap: texture_2d<f32>;

struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) tint: vec3f,
    @location(3) tangent: vec4f,
    @location(4) uv: vec2f,
    @location(5) @interpolate(flat) object: u32,
}
@vertex fn shadow_vertex(@location(0) p: vec3f) -> @builtin(position) vec4f {
    return scene.vp * vec4f(p,1.);
}
@vertex fn vertex(@location(0) p: vec3f, @location(1) n: vec3f,
    @location(2) c: vec3f, @location(3) t: vec4f, @location(4) uv: vec2f,
    @location(5) object: u32) -> Vertex {
    return Vertex(scene.vp * vec4f(p,1.),p,n,c,t,uv,object);
}

fn unit(v:vec3f) -> vec3f {
    return v * inverseSqrt(max(dot(v,v),1e-12));
}
fn shadow(light:Light,p:vec3f,n:vec3f) -> vec2f {
    let layer=i32(light.direction.w);
    if layer < 0 || scene.options.x==2. { return vec2f(0.); }
    let projected=light.vp * vec4f(p+n*light.params.x,1.);
    let scale=vec2f(textureDimensions(depths));
    let center=(projected.xy*vec2f(.5,-.5)+.5)*scale;
    let texel=light.params.y;
    let receiver=vec3f(center,projected.z);
    let plane=cross(dpdx(receiver),dpdy(receiver));
    let slope=-plane.xy*sign(plane.z)/max(abs(plane.z),1e-12);
    let grad=slope*min(1.,6.*texel/max(length(slope),1e-10));
    let z=projected.z-light.params.z*texel;
    let origin=vec2i(floor(center));
    let sub=vec2f(origin)+.5-center;
    let width=clamp(light.params.w,.1,3.);
    var occlusion=vec2f(0.);
    var total=0.;
    for(var y=-2;y<=2;y++){
        for(var x=-2;x<=2;x++){
            let offset=vec2i(x,y);
            let delta=vec2f(offset)+sub;
            let r2=dot(delta,delta);
            let w=exp(-.72*r2/(width*width))*(1.-smoothstep(3.0,6.25,r2));
            let sampleZ=textureLoad(depths,origin+offset,layer,0);
            let raw=z-sampleZ;
            let corrected=raw+dot(delta,grad)-texel*(.03+.024*r2);
            let spread=max(.38*texel,1e-8);
            occlusion+=w*smoothstep(vec2f(0.),vec2f(spread),vec2f(corrected,raw));
            total+=w;
        }
    }
    let result=occlusion/max(total,1e-6);
    return result;
}

const PI=3.14159265;
const LUMA=vec3f(.2126,.7152,.0722);
fn fifth(v:f32)->f32 {return v*v*v*v*v;}
fn fresnel(f:vec3f,x:f32)->vec3f {return f+(1.-f)*fifth(1.-clamp(x,0.,1.));}
fn sky(n:vec3f)->vec3f {return mix(scene.ground.rgb,scene.sky.rgb,n.y*.5+.5);}
fn tone(rgb:vec3f)->vec3f {
    let input=mat3x3f(vec3f(.59719,.076,.02840),vec3f(.35458,.90834,.13383),vec3f(.04823,.01566,.83777));
    let output=mat3x3f(vec3f(1.60475,-.10208,-.00327),vec3f(-.53108,1.10813,-.07276),vec3f(-.07367,-.00605,1.07602));
    let x=input*max(vec3f(0.),rgb*(scene.eye.w/.6));
    let fit=(x*(x+.0245786)-.000090537)/(x*(.983729*x+.432951)+.238081);
    return clamp(output*fit,vec3f(0.),vec3f(1.));
}
struct Sample {
    color: vec3f,
    lit: vec3f,
    clay: vec3f,
    signals: vec4f,
    normal: vec3f,
    base: vec3f,
    finish: vec3f,
    controls: vec2f,
}
fn fiberLobe(axis:vec3f,n:vec3f,h:vec3f,shift:f32,width:f32)->f32 {
    let d=dot(h,axis*cos(shift)+n*sin(shift))/width;
    return exp(-.5*d*d)/width;
}
fn evaluate(v:Vertex,front:bool) -> Sample {
    let base=textureSample(baseMap,repeatSampler,v.uv).rgb*v.tint;
    let orm=textureSample(ormMap,repeatSampler,v.uv).rgb;
    let spec=textureSample(specularMap,repeatSampler,v.uv).a * mat.optical.y;
    let bump=select(vec3f(0.,0.,1.),textureSample(normalMap,repeatSampler,v.uv).xyz*2.-1.,mat.optical.z>.5);
    let geo=unit(v.normal)*select(-1.,1.,front);
    let t=unit(v.tangent.xyz-geo*dot(v.tangent.xyz,geo));
    let b=cross(geo,t)*v.tangent.w;
    let n=unit(t*bump.x+b*bump.y+geo*bump.z);
    let view=scene.eye.xyz;
    let nv=clamp(dot(n,view),.001,1.);
    let variance=max(0.,1.-dot(bump,bump));
    let intrinsic=orm.g*mat.finish.x;
    let rough=clamp(sqrt(sqrt(pow(intrinsic,4.)+.5*variance)),.065,1.);
    let metal=orm.b*mat.finish.y;
    let f0=mix(vec3f(.04*spec),base,metal);
    let diffuse=base*(1.-metal)*(1.-f0);
    let alpha=rough*rough;
    let ax=mix(alpha,1.,mat.optical.x*mat.optical.x);
    let ay=alpha;
    let vt=vec3f(ax*dot(view,t),ay*dot(view,b),nv);
    let reflectance=fresnel(f0,nv);
    let reflection=sky(reflect(-view,n))*reflectance*(1.-.52*rough)*orm.r*mix(1.,.26,mat.fiber.x);
    var color=(sky(n)*diffuse*orm.r+reflection);
    var lit=color;
    var clay=sky(geo)*.55;
    var glint=reflection;
    var risk=0.;
    var loss=vec2f(0.);
    var total=0.;
    for(var i=0u;i<u32(scene.options.y);i++){
        let l=scene.lights[i];
        let dir=l.direction.xyz;
        let pair=shadow(l,v.world,geo);
        let shade=select(pair.x,pair.y,scene.options.x==1.);
        let nl=max(0.,dot(n,dir));
        let h=unit(view+dir);
        let nh=clamp(dot(n,h),0.,1.);
        let vh=clamp(dot(view,h),0.,1.);
        let hv=vec3f(dot(h,t)/ax,dot(h,b)/ay,nh);
        let q=max(dot(hv,hv),.001);
        let distribution=1./(PI*ax*ay*q*q);
        let lt=vec3f(ax*dot(dir,t),ay*dot(dir,b),nl);
        let visibility=.5/max(nl*length(vt)+nv*length(lt),1e-6);
        let gloss=distribution*visibility*fresnel(f0,vh);
        let inverse=1./max(.04,mat.finish.w*mat.finish.w);
        let fuzz=mat.finish.z*(2.+inverse)*pow(max(1.-nh*nh,1e-6),.5*inverse)
            / (2.*PI*max(4.*(nl+nv-nl*nv),.01));
        let radiance=l.flux.rgb*nl;
        var specular=gloss+fuzz;
        var transmitted=vec3f(0.);
        if mat.fiber.x>.5 {
            let axis=unit(b-n*dot(b,n));
            let width=.045+.34*alpha;
            let primary=fiberLobe(axis,n,h,-mat.fiber.w,width);
            let secondary=fiberLobe(axis,n,h,1.6*mat.fiber.w,width*1.65);
            let pigment=sqrt(base);
            specular=.014*spec*(vec3f(primary)+mat.fiber.y*secondary*pigment)*sqrt(nh);
            let rim=max(0.,-dot(n,dir))*pow(1.-nv,2.)*max(0.,-dot(view,dir));
            transmitted=l.flux.rgb*mat.fiber.z*rim*pigment/PI;
        }
        let direct=(diffuse/PI+specular)*radiance+transmitted;
        let power=dot(radiance,LUMA);
        risk+=max(0.,pair.y-pair.x)*power;
        loss+=pair*power;
        total+=power;
        lit+=direct;
        color+=direct*(1.-shade);
        glint+=specular*radiance*(1.-shade);
        clay+=l.flux.rgb*(.55/PI)*max(dot(geo,dir),0.);
    }
    let peak=max(max(color.r,color.g),color.b)*scene.eye.w;
    let pair=loss/max(total,.1);
    let signals=vec4f(select(pair.x,pair.y,scene.options.x==1.),dot(glint,LUMA)*scene.eye.w,smoothstep(1.5,8.,peak),risk/max(total,.1));
    return Sample(tone(color),tone(lit),tone(clay),signals,geo*.5+.5,base,vec3f(orm.r,rough,metal),pair);
}
@fragment fn beauty(v:Vertex,@builtin(front_facing) front:bool)->@location(0) vec4f {
    let s=evaluate(v,front);
    if !front && mat.optical.w<.5 {discard;}
    var result=s.color;
    switch u32(scene.options.z){
        case 1u:{result=s.lit;}
        case 2u:{result=s.clay;}
        case 3u:{result=s.base;}
        case 4u:{result=s.normal;}
        case 5u:{result=vec3f(s.signals.r);}
        case 6u:{result=vec3f(s.signals.g);}
        case 7u:{result=vec3f(s.finish.y);}
        case 8u:{result=vec3f(s.finish.z);}
        case 9u:{result=vec3f(s.signals.a);}
        default:{}
    }
    return vec4f(result,1.);
}
fn srgb(v:vec3f)->vec3f {
    let rgb=clamp(v,vec3f(0.),vec3f(1.));
    return select(1.055*pow(rgb,vec3f(1./2.4))-.055,12.92*rgb,rgb<=vec3f(.0031308));
}
struct Info {
    @location(0) color:u32,
    @location(1) lit:u32,
    @location(2) clay:u32,
    @location(3) signals:u32,
    @location(4) id:u32,
    @location(5) normal:u32,
    @location(6) base:u32,
    @location(7) depth:u32,
}
@fragment fn inspect(v:Vertex,@builtin(front_facing) front:bool)->Info {
    let s=evaluate(v,front);
    if !front && mat.optical.w<.5 {discard;}
    return Info(pack4x8unorm(vec4f(srgb(s.color),1.)),pack4x8unorm(vec4f(srgb(s.lit),s.controls.x)),
        pack4x8unorm(vec4f(srgb(s.clay),s.controls.y)),pack4x8unorm(s.signals),v.object,
        pack4x8unorm(vec4f(s.normal,s.finish.y)),pack4x8unorm(vec4f(srgb(s.base),s.finish.z)),
        bitcast<u32>(dot(v.world,scene.eye.xyz)));
}
