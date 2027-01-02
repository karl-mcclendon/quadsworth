import * as T from './three.js'

export { T }

const axis = new T.Vector3(0, 1, 0)

const manager = new T.LoadingManager()
manager.setURLModifier((url) => {
  if (!url.startsWith('blob:') && !url.startsWith('data:')) throw Error('Only embedded assets are supported')
  return url
})
const loader = new T.GLTFLoader(manager)
const clay = new T.MeshStandardMaterial({ color: 0xd2d1cc, roughness: 0.77, side: T.DoubleSide })
const normals = new T.MeshNormalMaterial({ side: T.DoubleSide })
const wire = new T.MeshBasicMaterial({ color: 0x98cbda, wireframe: true })
class FiberLighting extends T.PhysicalLightingModel {
  constructor(fiber, direction, sheen) {
    super(false, sheen)
    this.direction = direction
    this.fiber = fiber
  }
  direct({ lightDirection: l, lightColor, reflectedLight }) {
    const { secondary, shift_deg, backlight } = this.fiber
    const n = T.normalView
    const v = T.positionViewDirection
    const h = v.add(l).normalize()
    const guide = this.direction ?? T.bitangentView
    const axis = guide.sub(n.mul(n.dot(guide))).normalize()
    const width = T.roughness.pow(2).mul(0.34).add(0.045)
    const shift = (shift_deg * Math.PI) / 180
    const lobe = (angle, spread) => {
      const direction = axis.mul(Math.cos(angle)).add(n.mul(Math.sin(angle)))
      const d = h.dot(direction).div(spread)
      return d.mul(d).mul(-0.5).exp().div(spread)
    }
    const pigment = T.diffuseColor.rgb.sqrt()
    const primary = T.vec3(lobe(-shift, width))
    const tinted = pigment.mul(secondary).mul(lobe(1.6 * shift, width.mul(1.65)))
    const spec = primary.add(tinted).mul(0.014).mul(T.materialSpecularIntensity).mul(n.dot(h).clamp().sqrt())
    const nl = n.dot(l)
    const rim = nl.negate().max(0).mul(n.dot(v).clamp().oneMinus().pow(2)).mul(v.dot(l).negate().max(0))
    const forward = pigment.mul(rim).mul(backlight)
    const diffuse = T.diffuseColor.rgb.mul(nl.max(0)).add(forward).div(Math.PI)
    reflectedLight.directDiffuse.addAssign(lightColor.mul(diffuse))
    reflectedLight.directSpecular.addAssign(lightColor.mul(nl.max(0)).mul(spec))
  }
}

const grain = T.wgslFn(`fn grain(p: vec4f, period: f32) -> vec2f {
  let radius = length(p.xy);
  let theta = atan2(p.y, p.x + 0.000001);
  let bands = round(p.w);
  let wrap = bands > 0.0;
  let angle = select(6.2831853*p.x/period,theta*bands,wrap);
  let bend = 0.45*sin(0.22*p.z+sin(theta*5.0))+0.23*sin(p.z*0.53+2.0*theta);
  let a = angle+bend;
  let b = select(1.73*angle,theta*round(1.73*bands),wrap)+1.5*bend+1.7;
  let c = select(0.41*angle,theta*max(1.0,round(0.41*bands)),wrap)+0.8*bend+3.1;
  let pixel = max(length(dpdx(p.xy)),length(dpdy(p.xy)));
  let width = select(pixel/period,pixel*bands/(6.2831853*max(radius,0.05)),wrap);
  let fade = (vec3f(1.0)-smoothstep(vec3f(0.14),vec3f(0.52),width*vec3f(1.0,1.73,0.41))) * vec3f(0.51,0.22,0.27);
  let phase = vec3f(a,b,c);
  return vec2f(dot(fade,sin(phase)),dot(fade,cos(phase)));
}`)

const normalVariance = T.wgslFn(`fn normalVariance(n: vec3f) -> f32 {
  let dx = dpdx(n);
  let dy = dpdy(n);
  let unresolved = max(0.0, 1.0 - length(n));
  return min(0.25, 0.5 * unresolved + 0.08 * (dot(dx, dx) + dot(dy, dy)));
}`)

function studioMaterial(material) {
  const directional = material.userData.quadsworth_directional
  const fiber = directional?.fiber ?? material.userData.quadsworth_fiber
  const micro = directional?.micro
  for (const texture of Object.values(material)) {
    if (texture?.isTexture && texture.generateMipmaps) texture.anisotropy = 8
  }
  if (!fiber && !micro && !material.normalMap) return material
  const result = Object.assign(new T.MeshPhysicalNodeMaterial(), material)
  if (material.normalMap) {
    const normal = T.texture(material.normalMap).xyz.mul(2).sub(1)
    result.roughnessNode = T.materialRoughness.pow(4).add(normalVariance(normal)).clamp().sqrt().sqrt()
  }
  let direction
  if (directional) {
    const guide = T.attribute('_qw_axis', 'vec3').transformDirection(T.modelViewMatrix)
    direction = guide
    if (material.anisotropyMap) {
      const map = T.texture(material.anisotropyMap)
      const cross = map.xy.mul(2).sub(1)
      const strand = T.bitangentView.mul(cross.x).sub(T.tangentView.mul(cross.y))
      const alignment = strand.dot(guide)
      const aligned = strand.mul(alignment.sign())
      const confidence = map.z.mul(2).clamp().mul(cross.length().clamp()).mul(alignment.abs().mul(4).clamp())
      direction = guide.mul(confidence.oneMinus()).add(aligned.mul(confidence)).normalize()
    }
    if (micro) {
      const { period_mm, contrast, slope } = micro
      if (![period_mm, contrast, slope].every(Number.isFinite) || period_mm <= 0) throw Error('Invalid directional microdetail')
      const pattern = grain(T.attribute('_qw_detail', 'vec4'), T.float(period_mm))
      result.colorNode = T.materialColor.mul(pattern.x.mul(contrast).add(1))
      result.normalNode = T.materialNormal.add(guide.cross(T.materialNormal).mul(pattern.y.mul(slope))).normalize()
    }
  }
  if (fiber) {
    const { secondary, backlight, shift_deg } = fiber
    if (![secondary, backlight, shift_deg].every(Number.isFinite)) throw Error('Invalid fiber material')
    result.setupLightingModel = () => new FiberLighting(fiber, direction, result.useSheen)
  }
  const key = result.customProgramCacheKey.bind(result)
  result.customProgramCacheKey = () => key() + ':' + JSON.stringify({ fiber, micro, directional })
  return result
}

export async function parseModel(buffer) {
  const root = (await loader.parseAsync(buffer, '')).scene
  root.updateMatrixWorld(true)
  root.traverse((mesh) => {
    if (!mesh.isMesh) return
    const base = studioMaterial(mesh.material)
    mesh.userData = {
      base,
      flat: new T.MeshBasicMaterial({
        color: base.color,
        map: base.map,
        side: base.side,
        vertexColors: base.vertexColors,
        toneMapped: false,
      }),
    }
    mesh.receiveShadow = mesh.castShadow = true
  })
  return root
}

export function materialFor(mesh, mode) {
  const { base, flat } = mesh.userData
  return { studio: base, clay, normals, wire, albedo: flat }[mode]
}

export function radiusOf(box) {
  return Math.max(0.001, box.getSize(new T.Vector3()).length() * 0.525)
}

export const directions = {
  front: [0, 0, 1],
  right: [1, 0, 0],
  left: [-1, 0, 0],
  top: [0, 1, 0.00001],
  bottom: [0, -1, 0.00001],
  back: [0, 0, -1],
  three: [0.75, 0.27, 1],
}

export function fitSpan(bounds, direction, width, height) {
  const size = bounds.getSize(new T.Vector3())
  return Math.max(
    (size.y * height) / Math.max(height * 0.65, height - 220),
    ((Math.abs(direction[0]) > 0.99 ? size.z : size.x) * height) / width,
    size.z * 0.25,
  ) * 1.08
}

export function viewSpan(camera, target) {
  return camera.isOrthographicCamera
    ? (camera.top - camera.bottom) / camera.zoom
    : 2 * camera.position.distanceTo(target) * Math.tan((camera.fov * Math.PI) / 360)
}

export function renderScene(renderer, scene, camera, center, radius, target) {
  const depth = center.clone().sub(camera.position).dot(camera.getWorldDirection(new T.Vector3()))
  const minimum = camera.isOrthographicCamera
    ? 0
    : Math.min(0.01 * radius, 0.05 * camera.position.distanceTo(target))
  camera.near = Math.max(minimum, depth - radius)
  camera.far = Math.max(camera.near + radius, depth + radius)
  camera.updateProjectionMatrix()
  renderer.render(scene, camera)
}

export function placeCamera(camera, target, direction, span, aspect, radius) {
  const ortho = camera.isOrthographicCamera
  const distance = ortho ? 4 * radius : span / (2 * Math.tan(Math.PI / 12))
  if (ortho)
    Object.assign(camera, {
      zoom: 1,
      top: span / 2,
      bottom: -span / 2,
      right: (span * aspect) / 2,
      left: (-span * aspect) / 2,
    })
  else camera.aspect = aspect
  camera.position.copy(target).addScaledVector(direction, distance)
  camera.updateProjectionMatrix()
}

export async function createRenderer(canvas, fail) {
  const opts = { canvas, antialias: true, alpha: true }
  if (!navigator.gpu) throw new Error('This viewer requires WebGPU')
  const renderer = new T.WebGPURenderer(opts)
  await renderer.init()
  if (!renderer.backend.isWebGPUBackend) throw new Error('WebGPU initialization failed')
  renderer.backend.device.addEventListener('uncapturederror', (event) => fail(event.error))
  renderer.backend.device.lost.then((info) => fail(Error(info.message || 'WebGPU device lost')))
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2))
  renderer.toneMapping = T.ACESFilmicToneMapping
  renderer.shadowMap.enabled = true
  renderer.shadowMap.type = T.PCFShadowMap
  renderer.setClearColor(0, 0)
  return renderer
}

const filterShadow = T.wgslFn(`fn filterShadow(depths: texture_depth_2d, coord: vec3f, pitch: f32) -> f32 {
  let size = vec2i(textureDimensions(depths));
  let center = coord.xy * vec2f(size);
  let receiver = vec3f(center, coord.z);
  let plane = cross(dpdx(receiver), dpdy(receiver));
  let slope = -plane.xy * sign(plane.z) / max(abs(plane.z), 1e-12);
  let gradient = slope * min(1., 6. * pitch / max(length(slope), 1e-10));
  let origin = vec2i(floor(center));
  let sub = vec2f(origin) + 0.5 - center;
  var shadow = 0.;
  var total = 0.;
  for (var y = -2; y <= 2; y++) {
    for (var x = -2; x <= 2; x++) {
      let offset = vec2i(x, y);
      let pixel = origin + offset;
      if (any(pixel < vec2i(0)) || any(pixel >= size)) { continue; }
      let delta = vec2f(offset) + sub;
      let r2 = dot(delta, delta);
      let weight = exp(-0.72 * r2) * (1. - smoothstep(3., 6.25, r2));
      let depth = textureLoad(depths, pixel, 0);
      let error = coord.z + dot(gradient, delta) - depth - pitch * (0.03 + 0.024 * r2);
      shadow += weight * smoothstep(0., 0.38 * pitch, error);
      total += weight;
    }
  }
  return 1. - shadow / max(total, 1e-6);
}`)

export function createLighting(scene) {
  let key = new T.DirectionalLight(0xffebd7, 2.82)
  const rig = [
    [key, [-3.4, 4.6, 4.1]],
    [new T.DirectionalLight(0xc4deff, 0.98), [4, 1.55, 3.2]],
    [new T.DirectionalLight(0xffdbb8, 2.45), [2.4, 3.1, -4.3]],
    [new T.DirectionalLight(0xb9dfff, 0.45), [-3.2, 1.3, -3.2]],
  ]
  for (const [light] of rig) scene.add(light, light.target)
  scene.add(new T.HemisphereLight(0xe2efff, 0xf8c6a0, 0.62))

  function update(
    renderer,
    meshes,
    center,
    radius,
    { size = 8192, rotation = 0, exposure = 1, rebind = false } = {},
  ) {
    if ((rebind === true && size) || key.castShadow !== size > 0 || (size && key.shadow.mapSize.x !== size)) {
      const prior = key
      key = new T.DirectionalLight(prior.color, prior.intensity)
      rig[0][0] = key
      scene.remove(prior, prior.target)
      scene.add(key, key.target)
      prior.dispose()
      clay.needsUpdate = true
      for (const mesh of meshes) mesh.userData.base.needsUpdate = true
    }
    renderer.toneMappingExposure = exposure
    for (const [light, d] of rig) {
      light.position.copy(
        new T.Vector3()
          .fromArray(d)
          .normalize()
          .applyAxisAngle(axis, (rotation * Math.PI) / 180)
          .multiplyScalar(3 * radius)
          .add(center),
      )
      light.target.position.copy(center)
    }
    const s = key.shadow
    key.castShadow = size > 0
    if (size) {
      s.mapSize.set(size, size)
      const pitch = (2 * radius) / size
      s.normalBias = 0.32 * pitch
      Object.assign(s.camera, {
        left: -radius,
        right: radius,
        top: radius,
        bottom: -radius,
        near: 0.1 * radius,
        far: 6 * radius,
      })
      const depthPitch = pitch / (s.camera.far - s.camera.near)
      s.bias = -0.28 * depthPitch
      s.filterNode = ({ depthTexture, shadowCoord }) =>
        filterShadow(T.texture(depthTexture), shadowCoord, depthPitch)
      s.camera.updateProjectionMatrix()
      s.autoUpdate = false
      s.needsUpdate = true
    }
  }

  return {
    update,
    refresh() {
      key.shadow.needsUpdate = true
    },
  }
}
