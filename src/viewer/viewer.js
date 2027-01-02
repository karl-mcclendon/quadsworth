import { fetchIndices, poseData, deform, drawBones } from './rig.js'
import {
  T,
  createRenderer,
  createLighting,
  parseModel,
  materialFor,
  radiusOf,
  placeCamera,
  directions,
  fitSpan,
  viewSpan,
  renderScene,
} from './studio.js'

const $ = (id) => document.getElementById(id)
const all = (query) => document.querySelectorAll(query)
const icons = {
  layers: 'M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5',
  sliders: 'M4 7h5m4 0h7M4 17h9m4 0h3M9 5h4v4H9zM13 15h4v4h-4z',
  history: 'M3 11a9 9 0 1 1 2 7M3 5v6h6m3-4v6l4 2',
  camera: 'M3 7h4l2-3h6l2 3h4v13H3zM16 13a4 4 0 1 1-8 0 4 4 0 1 1 8 0',
  expand: 'M3 9V3h6m6 0h6v6M3 15v6h6m6 0h6v-6',
  pointer: 'M4 3l16 9-7 2-4 7z',
  ruler: 'M2 16 16 2l6 6-14 14zM6 12l3 3m1-7 2 2m2-6 3 3',
  region: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
  focus: 'M5 3H3v4m16-4h2v4M3 17v4h4m10 0h4v-4M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0',
  fit: 'M12 3v18M3 12h18M8 7l4-4 4 4M8 17l4 4 4-4M7 8l-4 4 4 4m10 0 4-4-4-4',
  close: 'M6 6l12 12M18 6 6 18',
  sun: 'M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5',
  sphere: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M7 11c.6-2 2-3.5 4-4',
  paint: 'M3 14 13 4l7 7-10 10zM6 2l7 7M6 11h14m1 5-1 3h2z',
  normal: 'M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5m-9 5v10',
  mesh: 'M3 4h18v16H3zM3 12h18M12 4v16M3 20 21 4M3 12l9-8m0 16 9-8',
  eye: 'M2 12Q12-3 22 12 12 27 2 12M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
  off: 'M2 2l20 20M3 11l-1 1q4 7 12 7M9 6q7-3 13 6l-2 3',
}
function icon(b, key) {
  b.setAttribute('aria-label', b.title || b.textContent)
  b.insertAdjacentHTML(
    'afterbegin',
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="' +
      icons[key] +
      '"/></svg>',
  )
}
for (const b of all('[data-icon]')) icon(b, b.dataset.icon)
function element(tag, parent, text = '', style = '') {
  const e = document.createElement(tag)
  e.textContent = text
  e.className = style
  parent.append(e)
  return e
}
function button(parent, label, action, symbol = '', style = '') {
  const b = element('button', parent, symbol ? '' : label, style)
  b.title = label
  if (symbol) icon(b, symbol)
  b.onclick = (event) => {
    event.preventDefault()
    action()
  }
  return b
}
function message(text = '') {
  $('message').textContent = text
  $('message').hidden = !text
}
function fail(error) {
  renderedRevision = null
  fault = String(error.message || error)
  message(fault)
  console.error(error)
}
const canvas = $('viewport'),
  overlay = $('overlay'),
  scene = new T.Scene()
const vec = (a) => new T.Vector3().fromArray(a),
  mm = (v) => v.toArray().map((x) => x * 1000),
  meters = (a) => vec(a).multiplyScalar(0.001)
const axis = vec([0, 1, 0]),
  front = directions.front
const box = new T.Box3(),
  center = new T.Vector3()
let renderer,
  controls,
  camera,
  radius = 1,
  width = 1,
  height = 1,
  frame = 0
let model,
  manifest,
  revision,
  loading = false,
  renderedRevision = null,
  fault = '',
  side = 0,
  mode = 'studio',
  tool = 'select',
  selection = null
let saved = { regions: [], views: [] },
  dirty = false,
  measures = [],
  start = null,
  drag = 0
let cache = new Map(),
  meshes = [],
  parts = [],
  hidden = new Set(),
  axes = []
const ray = new T.Raycaster()
const lights = createLighting(scene)
function lighting(rebind = false) {
  lights.update(renderer, meshes, center, radius, {
    size: Number($('shadow').value),
    rotation: Number($('rotation').value),
    exposure: Number($('exposure').value),
    rebind,
  })
  invalidate()
}
function pose() {
  const delta = camera.position.clone().sub(controls.target)
  const span = viewSpan(camera, controls.target)
  return {
    center_mm: mm(controls.target),
    direction: delta.normalize().toArray(),
    span_mm: span * 1000,
    up: axis.clone().applyQuaternion(camera.quaternion).toArray(),
    projection: camera.isOrthographicCamera ? 'ortho' : 'perspective',
  }
}
function position(p) {
  const aspect = width / height,
    span = p.span_mm * 0.001,
    ortho = p.projection === 'ortho'
  const target = meters(p.center_mm),
    direction = vec(p.direction).normalize()
  if (
    ![...direction.toArray(), ...target.toArray(), span].every(Number.isFinite) ||
    !direction.lengthSq() ||
    span <= 0
  )
    throw Error('Invalid camera')
  if (!camera || !!camera.isOrthographicCamera !== ortho) {
    controls?.dispose()
    camera = ortho ? new T.OrthographicCamera() : new T.PerspectiveCamera(30, aspect)
    controls = new T.OrbitControls(camera, canvas)
    controls.zoomToCursor = true
    controls.enabled = tool === 'select'
    controls.addEventListener('change', invalidate)
  }
  placeCamera(camera, target, direction, span, aspect, radius)
  controls.target.copy(target)
  controls.update()
  $('projection').textContent = ortho ? 'Ortho' : 'Perspective'
  invalidate()
}
function fit(bounds = box, direction = front) {
  if (bounds.isEmpty()) return
  const span = fitSpan(bounds, direction, width, height)
  position({ ...pose(), center_mm: mm(bounds.getCenter(new T.Vector3())), span_mm: 1000 * span, direction })
}
function resize() {
  const p = camera ? pose() : { center_mm: [0, 0, 0], span_mm: 2000, direction: front, projection: 'ortho' }
  width = canvas.clientWidth || 1
  height = canvas.clientHeight || 1
  renderer.setSize(width, height, false)
  position(p)
}
function draw() {
  if (frame) cancelAnimationFrame(frame)
  frame = 0
  renderScene(renderer, scene, camera, center, radius, controls.target)
  guides()
}

async function verifyFrame() {
  const device = renderer.backend.device
  device.pushErrorScope('validation')
  let validation
  try {
    draw()
  } finally {
    validation = device.popErrorScope()
  }
  const [error] = await Promise.all([validation, device.queue.onSubmittedWorkDone()])
  if (error) throw error
  if (fault) throw Error(fault)
  renderedRevision = revision
}

function ready() {
  return !!model && !!revision && revision === renderedRevision && !loading && !fault
}

function invalidate() {
  if (!frame)
    frame = requestAnimationFrame(() => {
      frame = 0
      try {
        draw()
      } catch (e) {
        fail(e)
      }
    })
}
function mmPerPixel(point) {
  if (camera.isOrthographicCamera) return pose().span_mm / height
  const depth = -meters(point).applyMatrix4(camera.matrixWorldInverse).z
  return (2000 * Math.max(camera.near, depth) * Math.tan((camera.fov * Math.PI) / 360)) / height
}
let posedRecords = []
let activePose = 'Rest'
let skeletonVisible = false
function jointMatrices() {
  return activePose === 'Rest' ? null : model.rig.poses[activePose]
}
function showBones(on) {
  if (typeof on !== 'boolean' || (on && !model.rig)) throw Error('Expected a rig and boolean skeleton state')
  skeletonVisible = on
  $('skeleton').toggleAttribute('hidden', !on)
  $('bones').classList.toggle('active', on)
  $('bones').setAttribute('aria-pressed', String(on))
  invalidate()
}
let poseRequest = 0
async function changePose(name) {
  if (name !== 'Rest' && !Object.hasOwn(model.rig?.poses || {}, name)) throw Error('Unknown rig pose')
  const request = ++poseRequest
  const data = await poseData(model.rig, name, fetchData)
  if (request !== poseRequest) return
  activePose = name
  $('pose').value = name
  deform(posedRecords, data, box)
  box.getCenter(center)
  radius = radiusOf(box)
  measures = []
  selection = selection?.region ? resolve(selection.region) : null
  if (!$('inspect').hidden) inspect()
  lighting()
}
function guides() {
  if (skeletonVisible) drawBones($('skeleton'), model.rig, jointMatrices(), camera, width, height)
  const ctx = $('axes').getContext('2d')
  ctx.clearRect(0, 0, 180, 180)
  ctx.font = 'bold 21px system-ui'
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  axes = []
  for (const [i, label, color] of [
    [0, 'X', '#ff9090'],
    [1, 'Y', '#8ce6ce'],
    [2, 'Z', '#8fbaff'],
  ]) {
    for (const sign of [-1, 1]) {
      const d = [0, 0, 0]
      d[i] = sign
      const a = vec(d).applyQuaternion(camera.quaternion.clone().invert())
      axes.push({ x: 90 + a.x * 61, y: 90 - a.y * 61, z: a.z, d, label: sign === 1 ? label : '', color })
    }
  }
  for (const a of axes.sort((a, b) => a.z - b.z)) {
    ctx.globalAlpha = a.label ? 1 : 0.45
    ctx.strokeStyle = ctx.fillStyle = a.color
    ctx.beginPath()
    ctx.moveTo(90, 90)
    ctx.lineTo(a.x, a.y)
    ctx.lineWidth = 3
    ctx.stroke()
    ctx.beginPath()
    ctx.arc(a.x, a.y, a.label ? 17 : 7, 0, Math.PI * 2)
    ctx.fill()
    ctx.fillStyle = '#111723'
    ctx.fillText(a.label, a.x, a.y)
  }
  const dots = measures.length ? measures : selection?.point_mm ? [selection.point_mm] : []
  const points = dots
    .map((v) => meters(v).project(camera))
    .map((p) => [((1 + p.x) * width) / 2, ((1 - p.y) * height) / 2])
  const [line, first, second, label] = overlay.children
  function show(e, attrs, on) {
    e.toggleAttribute('hidden', !on)
    if (on) for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v)
  }
  const [[x, y] = [], [u, v] = []] = points
  show(
    first,
    {
      cx: x,
      cy: y,
      r: drag || (selection?.region ? selection.region.radius_mm / mmPerPixel(selection.point_mm) : 0) || 5,
    },
    points.length,
  )
  show(second, { cx: u, cy: v, r: 5 }, points.length === 2)
  show(line, { x1: x, y1: y, x2: u, y2: v }, points.length === 2)
  show(label, { x: (x + u) / 2, y: (y + v) / 2 - 12 }, points.length === 2)
  if (points.length === 2) label.textContent = distance().toFixed(2) + ' mm'
}
function distance() {
  return vec(measures[0]).distanceTo(vec(measures[1]))
}
$('axes').onclick = (e) => {
  const scale = 180 / $('axes').clientWidth
  const hit = axes
    .slice()
    .reverse()
    .find((a) => Math.hypot(a.x - e.offsetX * scale, a.y - e.offsetY * scale) < 24)
  if (hit) position({ ...pose(), direction: hit.d })
}

function dispose(root) {
  root.traverse((mesh) => {
    if (!mesh.isMesh) return
    mesh.geometry.dispose()
    const base = mesh.userData.base || mesh.material
    for (const t of Object.values(base))
      if (t?.isTexture) {
        t.image?.close?.()
        t.dispose()
      }
    base.dispose()
    mesh.userData.flat?.dispose()
  })
}
async function fetchData(path) {
  const res = await fetch(path)
  if (!res.ok) throw Error('Model changed during transfer. Retrying…')
  return res
}
async function load(nextSide) {
  if (loading) return
  loading = true
  const next = new Map()
  try {
    const doc = await (await fetchData('manifest')).json()
    const m = doc.models[nextSide]
    if (!m) throw Error('Model unavailable')
    const pending = m.chunks.slice()
    let completed = 0
    async function worker() {
      while (pending.length) {
        const { id } = pending.shift()
        let root = cache.get(id)
        if (!root) {
          const response = await fetchData(id)
          root = await parseModel(await response.arrayBuffer())
        }
        next.set(id, root)
        completed++
        if (!model) message('Loading geometry · ' + completed + ' / ' + m.chunks.length)
      }
    }
    const workers = await Promise.allSettled(Array.from({ length: 4 }, worker))
    for (const w of workers) if (w.status === 'rejected') throw w.reason
    const records = []
    let index = 0
    for (const chunk of m.chunks) {
      next.get(chunk.id).traverse((mesh) => {
        if (!mesh.isMesh) return
        const g = mesh.geometry,
          count = (g.index || g.attributes.position).count / 3
        const material = chunk.material || mesh.userData.base.name || 'Default'
        const name = mesh.name || 'Mesh ' + ++index
        const group = material.split(/[._:/-]/)[0] || material
        let first = 0
        const ranges = (chunk.groups?.[material] || chunk.ranges || [{ name, count }]).map((r) => {
          const bounds = r.bounds
            ? new T.Box3(meters(r.bounds[0]), meters(r.bounds[1]))
            : new T.Box3().setFromObject(mesh)
          const record = { ...r, mesh, material, group, first, bounds }
          first += r.count
          return record
        })
        if (first !== count) throw Error('Mismatched source triangle count for ' + material)
        records.push({ mesh, ranges })
      })
    }
    if (!records.length) throw Error('No triangle meshes to inspect')
    await fetchIndices(records, m.rig, fetchData)
    const nextPose = Object.hasOwn(m.rig?.poses || {}, activePose) ? activePose : 'Rest'
    const data = await poseData(m.rig, nextPose, fetchData)
    await renderer.backend.device.queue.onSubmittedWorkDone()
    const retired = []
    for (const [id, root] of cache) {
      scene.remove(root)
      if (!next.has(id)) retired.push(root)
    }
    const initial = !model
    cache = next
    for (const root of next.values()) scene.add(root)
    manifest = doc
    model = m
    revision = doc.revision
    side = nextSide
    meshes = records.map((r) => r.mesh)
    parts = records.flatMap((r) => r.ranges)
    for (const { mesh, ranges } of records) mesh.userData.ranges = ranges
    posedRecords = records
    const names = ['Rest', ...Object.keys(m.rig?.poses || {})]
    poseRequest++
    activePose = nextPose
    $('pose').replaceChildren(...names.map((name) => new Option(name, name)))
    $('pose').hidden = names.length === 1
    $('pose').value = activePose
    $('bones').hidden = !m.rig
    showBones(skeletonVisible && !!m.rig)
    deform(records, data, box)
    if (initial && m.only?.length)
      for (const r of parts) {
        if (
          !m.only.some((pattern) =>
            pattern.endsWith('*') ? r.name.startsWith(pattern.slice(0, -1)) : r.name === pattern,
          )
        )
          hidden.add(r.name)
      }
    box.getCenter(center)
    radius = radiusOf(box)
    if (initial) fit()
    $('name').textContent = m.name
    document.title = m.name + ' · Quadsworth'
    $('variant').hidden = !doc.variants.length
    const variants = doc.variants.map((name) => {
      const count = Number(name)
      const label = Number.isSafeInteger(count) && String(count) === name ? count.toLocaleString() : name
      return new Option(label, name)
    })
    $('variant').replaceChildren(new Option('Source', ''), ...variants)
    $('variant').value = doc.variant
    $('compare').hidden = doc.models.length < 2
    $('compare').textContent = side ? 'B → A' : 'A → B'
    $('compare').title = 'Switch comparison model'
    $('history').replaceChildren()
    for (const [i, edit] of m.history.entries()) {
      const entry = element(
        'div',
        $('history'),
        i + 1 + '　' + edit.name + (edit.steps > 1 ? ' · ' + edit.steps + ' steps' : ''),
        'value',
      )
      if (i >= m.cursor) entry.classList.add('dim')
    }
    if (!m.history.length) element('div', $('history'), 'No recorded edits', 'subtle')
    measures = []
    selection = selection?.region ? resolve(selection.region) : null
    if (!$('inspect').hidden) inspect()
    renderedRevision = null
    fault = ''
    try {
      visibility()
      lighting(!initial)
      await verifyFrame()
      message()
    } finally {
      for (const root of retired) dispose(root)
    }
  } catch (e) {
    for (const [id, root] of next) if (!cache.has(id)) dispose(root)
    fail(e)
  } finally {
    loading = false
  }
}
function visibility() {
  let triangles = 0
  const visible = new Set()
  for (const mesh of meshes) {
    const { ranges } = mesh.userData
    const mat = materialFor(mesh, mode)
    const g = mesh.geometry
    g.clearGroups()
    for (const r of ranges) {
      if (hidden.has(r.name)) continue
      visible.add(r.name)
      triangles += r.count
      const prev = g.groups.at(-1)
      if (prev && prev.start + prev.count === 3 * r.first) prev.count += 3 * r.count
      else g.addGroup(3 * r.first, 3 * r.count, 0)
    }
    mesh.visible = g.groups.length > 0
    mesh.material = mesh.visible && g.groups[0].count === (g.index || g.attributes.position).count ? mat : [mat]
  }
  for (const b of all('[data-mode]')) b.classList.toggle('active', b.dataset.mode === mode)
  $('stats').textContent =
    visible.size.toLocaleString() +
    (visible.size === 1 ? ' object' : ' objects') +
    '　·　' +
    triangles.toLocaleString() +
    (triangles === 1 ? ' triangle' : ' triangles')
  lights.refresh()
  if (!$('objects').hidden) tree()
  invalidate()
}
function groupBy(rows, field) {
  const map = new Map()
  for (const r of rows) {
    if (!map.has(r[field])) map.set(r[field], [])
    map.get(r[field]).push(r)
  }
  return map
}
function toggleButton(el, rows) {
  const on = rows.some((r) => !hidden.has(r.name))
  button(
    el,
    on ? 'Hide' : 'Show',
    () => {
      for (const r of rows) on ? hidden.add(r.name) : hidden.delete(r.name)
      visibility()
    },
    on ? 'eye' : 'off',
  )
  if (!on) el.classList.add('dim')
}
const expanded = new Set()
function tree() {
  const root = $('tree'),
    query = $('filter').value.trim().toLowerCase()
  root.replaceChildren()
  function branch(parent, name, rows, id) {
    const node = element('details', parent)
    node.open = !!query || expanded.has(id)
    node.ontoggle = () => {
      if (!query) node.open ? expanded.add(id) : expanded.delete(id)
    }
    const line = element('summary', node)
    element('b', line, name).title = name
    element('small', line, String(rows.length), 'subtle')
    toggleButton(line, rows)
    return node
  }
  const rows = parts.filter((r) => (r.name + ' ' + r.material).toLowerCase().includes(query))
  for (const [group, members] of groupBy(rows, 'group')) {
    const materials = groupBy(members, 'material')
    const parent = materials.size > 1 ? branch(root, group, members, 'g' + group) : root
    for (const [material, items] of materials) {
      const list = branch(parent, material, items, 'm' + material)
      for (const r of items) {
        const line = element('div', list, '', 'row')
        button(line, r.name, () => selectObject(r), '', 'item')
        toggleButton(line, [r])
      }
    }
  }
  if (!rows.length) element('div', root, 'No matching objects', 'subtle')
}
function panel(id) {
  if (id !== 'inspect') document.querySelector('aside').classList.remove('left')
  document.querySelector('aside').hidden = !id
  for (const section of all('section')) section.hidden = section.id !== id
  for (const b of all('[data-panel]')) b.classList.toggle('active', b.dataset.panel === id)
  $('title').textContent =
    { objects: 'Objects', studio: 'Scene', history: 'Edit history', inspect: 'Selection' }[id] || ''
  if (id === 'objects') tree()
  if (id === 'studio') bookmarks()
}
function isolate(name) {
  hidden = new Set(parts.filter((r) => r.name !== name).map((r) => r.name))
  visibility()
}
function selectObject(r) {
  selection = { object: r.name, material: r.material }
  measures = []
  inspect()
  invalidate()
}
function focus() {
  if (selection?.point_mm)
    position({
      ...pose(),
      center_mm: selection.point_mm,
      span_mm: selection.region?.radius_mm * 8 || pose().span_mm * 0.45,
    })
  else if (selection) fit(parts.find((r) => r.name === selection.object)?.bounds, pose().direction)
  else fit()
}
function inspect() {
  if (!selection) return panel(null)
  const root = $('inspect')
  root.replaceChildren()
  function field(k, v) {
    element('div', root, k, 'subtle')
    element('div', root, v, 'value')
  }
  field('Object', selection.object)
  field('Material', selection.material)
  if (selection.point_mm) {
    field('Position · mm', selection.point_mm.map((n) => n.toFixed(2)).join('　'))
    field('Triangle', selection.triangle)
    field('Normal', selection.normal.map((n) => n.toFixed(3)).join('　'))
  }
  if (selection.region) field('Region radius', selection.region.radius_mm.toFixed(2) + ' mm')
  const row = element('div', root, '', 'row')
  button(row, 'Focus', () => {
    focus()
    panel(null)
  })
  button(row, 'Isolate', () => isolate(selection.object))
  button(row, 'Show all', () => {
    hidden.clear()
    visibility()
  })
  if (selection.region) button(row, 'Save Region', saveRegion)
  document
    .querySelector('aside')
    .classList.toggle('left', !!selection.point_mm && meters(selection.point_mm).project(camera).x > 0)
  panel('inspect')
}
function resolve(region) {
  const anchor = region?.anchor
  if (
    !region?.topology ||
    !Number.isInteger(anchor?.triangle) ||
    !Array.isArray(anchor.barycentric) ||
    anchor.barycentric.length !== 3 ||
    !anchor.barycentric.every((n) => Number.isFinite(n) && n >= -1e-5) ||
    Math.abs(anchor.barycentric.reduce((a, b) => a + b, 0) - 1) > 1e-4 ||
    !Number.isFinite(region.radius_mm) ||
    region.radius_mm <= 0
  )
    return null
  for (const r of parts) {
    if (r.name !== region.object || r.topology !== region.topology) continue
    const { triangle, barycentric } = region.anchor
    const face = r.faces ? r.faces.indexOf(triangle) : triangle
    if (face < 0 || face >= r.count) continue
    const mesh = r.mesh,
      g = mesh.geometry,
      p = new T.Vector3(),
      n = new T.Vector3()
    for (let i = 0; i < 3; i++) {
      const k = 3 * (face + r.first) + i,
        idx = g.index ? g.index.getX(k) : k
      p.addScaledVector(new T.Vector3().fromBufferAttribute(g.attributes.position, idx), barycentric[i])
      n.addScaledVector(new T.Vector3().fromBufferAttribute(g.attributes.normal, idx), barycentric[i])
    }
    return {
      object: r.name,
      material: r.material,
      triangle,
      point_mm: mm(p.applyMatrix4(mesh.matrixWorld)),
      normal: n.applyNormalMatrix(new T.Matrix3().getNormalMatrix(mesh.matrixWorld)).toArray(),
      region,
    }
  }
  return null
}
function saveRegion() {
  if (!selection?.region) return
  saved.regions.push({ name: selection.object, region: selection.region, camera: pose() })
  dirty = true
  panel(null)
  const confirmation = 'Region ' + saved.regions.length + ' saved'
  hint(confirmation)
  setTimeout(() => {
    if ($('hint').textContent === confirmation) hint()
  }, 1200)
}
function bookmarks() {
  for (const key of ['views', 'regions']) {
    const root = $(key)
    root.replaceChildren()
    for (const [i, item] of saved[key].entries()) {
      const row = element('div', root, '', 'row')
      button(
        row,
        item.region ? 'Region ' + (i + 1) + ' · ' + item.name : item.name,
        () => {
          const hit = item.region ? resolve(item.region) : null
          if (item.region && !hit) return hint('Source topology changed. Select a new surface.')
          selection = hit
          measures = []
          position(item.camera)
          panel(null)
        },
        '',
        'item',
      )
      button(
        row,
        'Remove',
        () => {
          saved[key].splice(i, 1)
          dirty = true
          bookmarks()
        },
        'close',
      )
    }
    if (!saved[key].length)
      element(
        'div',
        root,
        key === 'regions' ? 'Press R and drag on the model to mark a region.' : 'Save the current camera here.',
        'subtle',
      )
  }
}

function hint(text = '') {
  $('hint').textContent = text
  $('hint').hidden = !text
}
function toolMode(value) {
  tool = value
  controls.enabled = tool === 'select'
  canvas.style.cursor = controls.enabled ? 'grab' : 'crosshair'
  for (const b of all('[data-tool]')) b.classList.toggle('active', b.dataset.tool === tool)
  measures = []
  selection = null
  drag = 0
  panel(null)
  hint(
    {
      select: '',
      measure: 'Pick two points to measure',
      region: 'Drag outward from a point to mark a region',
    }[tool],
  )
  invalidate()
}
function pick(e) {
  ray.setFromCamera(new T.Vector2((e.offsetX * 2) / width - 1, 1 - (e.offsetY * 2) / height), camera)
  const hit = ray.intersectObjects(
    meshes.filter((m) => m.visible),
    false,
  )[0]
  if (!hit) return null
  const r = hit.object.userData.ranges.find((r) => hit.faceIndex >= r.first && hit.faceIndex < r.first + r.count)
  if (!r) return null
  const triangle = r.faces?.[hit.faceIndex - r.first] ?? hit.faceIndex - r.first
  if (r.topology && hit.barycoord)
    return resolve({
      object: r.name,
      topology: r.topology,
      anchor: { triangle, barycentric: hit.barycoord.toArray() },
      radius_mm: 10 * mmPerPixel(mm(hit.point)),
    })
  const normal = (hit.normal || hit.face.normal)
    .clone()
    .applyNormalMatrix(new T.Matrix3().getNormalMatrix(hit.object.matrixWorld))
    .toArray()
  return { object: r.name, material: r.material, point_mm: mm(hit.point), normal, triangle }
}
canvas.addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return
  start = [e.offsetX, e.offsetY]
  if (tool !== 'select') canvas.setPointerCapture(e.pointerId)
  if (tool === 'region') {
    selection = pick(e)
    if (!selection?.region) hint('Pick a surface on an editable project')
    invalidate()
  }
})
function movement(e) {
  return Math.hypot(e.offsetX - start[0], e.offsetY - start[1])
}
canvas.addEventListener('pointermove', (e) => {
  if (tool === 'region' && start && selection?.region) {
    drag = Math.max(4, movement(e))
    invalidate()
  }
})
canvas.addEventListener('pointercancel', () => {
  start = null
  drag = 0
})
canvas.addEventListener('pointerup', (e) => {
  if (!start || e.button !== 0) return
  const moved = movement(e)
  start = null
  if (tool === 'region') {
    if (selection?.region) {
      const selected = selection
      selected.region.radius_mm = (drag || 10) * mmPerPixel(selected.point_mm)
      toolMode('select')
      selection = selected
      saveRegion()
    }
    drag = 0
  } else if (moved < 4) {
    const hit = pick(e)
    if (tool === 'measure') {
      if (!hit) return
      if (measures.length === 2) measures = []
      measures.push(hit.point_mm)
      hint(measures.length === 2 ? distance().toFixed(2) + ' mm · Esc to finish' : 'Pick the second point')
    } else {
      selection = hit
      inspect()
    }
  }
  invalidate()
})
canvas.ondblclick = (e) => {
  if (tool !== 'select') return
  selection = pick(e)
  if (selection) focus()
  panel(null)
}
async function set(value) {
  if (!model) throw Error('Model is still loading')
  const keys = [
    'region',
    'view',
    'mode',
    'projection',
    'camera',
    'select',
    'isolate',
    'hide',
    'rotation',
    'exposure',
    'shadows',
    'pose',
    'skeleton',
    'compare',
  ]
  if (!value || !Object.keys(value).length || Object.keys(value).some((k) => !keys.includes(k)))
    throw Error('Invalid viewer controls')
  if (value.hide !== undefined && !Array.isArray(value.hide)) throw Error('Expected an array of object names')
  if (value.mode !== undefined && !['studio', 'clay', 'albedo', 'normals', 'wire'].includes(value.mode))
    throw Error('Unknown mode')
  if (value.view !== undefined && value.view !== 'fit' && !Object.hasOwn(directions, value.view))
    throw Error('Unknown view')
  for (const name of [value.select, value.isolate, ...(value.hide || [])]) {
    if (name && !parts.some((r) => r.name === name)) throw Error('Unknown object ' + name)
  }
  if (value.shadows != null && ![0, 2048, 4096, 8192].includes(value.shadows)) throw Error('Invalid shadow size')
  if ('pose' in value) await changePose(value.pose)
  if ('skeleton' in value) showBones(value.skeleton)
  if (value.view === 'fit') fit()
  const p = { ...pose(), ...value.camera }
  if (value.view && value.view !== 'fit') p.direction = directions[value.view]
  if (value.projection) p.projection = value.projection
  if (!['ortho', 'perspective'].includes(p.projection)) throw Error('Unknown projection')
  position(p)
  if ('select' in value) {
    if (value.select) selectObject(parts.find((r) => r.name === value.select))
    else toolMode('select')
  }
  if ('region' in value) {
    const match = resolve(value.region)
    if (!match) throw Error('Unresolvable surface region')
    toolMode('select')
    selection = match
    invalidate()
  }
  if ('isolate' in value) value.isolate ? isolate(value.isolate) : hidden.clear()
  if (value.hide) hidden = new Set(value.hide)
  if (value.mode) mode = value.mode
  if ('hide' in value || 'isolate' in value || value.mode) visibility()
  for (const [field, id] of [
    ['rotation', 'rotation'],
    ['exposure', 'exposure'],
    ['shadows', 'shadow'],
  ]) {
    if (field in value) {
      $(id).value = value[field]
      lighting()
    }
  }
  if ('compare' in value && Number(value.compare) !== side) {
    if (!manifest.models[Number(value.compare)]) throw Error('Missing comparison model')
    return load(Number(value.compare))
  }
}
function state() {
  return {
    ready: ready(),
    rendered_revision: renderedRevision,
    revision,
    model: model?.name,
    pose: activePose,
    skinning: model?.rig?.skinning,
    poses: Object.keys(model?.rig?.poses || {}),
    joints: model?.rig?.joints.length || 0,
    skeleton: skeletonVisible,
    variant: manifest?.variant,
    variants: manifest?.variants,
    compare: side,
    mode,
    tool,
    engine: $('engine').textContent,
    viewport: [width, height],
    camera: pose(),
    selection,
    hidden: [...hidden],
    measurement_mm: measures.length === 2 ? distance() : null,
    objects: new Set(parts.map((r) => r.name)).size,
    materials: meshes.length,
    triangles: parts.reduce((n, r) => n + r.count, 0),
    rotation: +$('rotation').value,
    exposure: +$('exposure').value,
    shadows: +$('shadow').value,
    regions: saved.regions.length,
    views: saved.views.length,
    viewer_error: fault || null,
  }
}
async function capture() {
  if (!ready()) throw Error(fault || 'Waiting for rendered revision')
  draw()
  const blob = await new Promise((resolve) => canvas.toBlob(resolve, 'image/png'))
  if (!blob) throw Error('Capture failed')
  return blob
}
let pendingVariant
$('pose').onchange = () => changePose($('pose').value).catch(fail)
$('bones').onclick = () => showBones(!skeletonVisible)
$('variant').onchange = () => { pendingVariant = $('variant').value }
function connect() {
  const ws = new WebSocket(new URL('ws', location.href).href.replace(/^http/, 'ws'))
  function heartbeat() {
    if (ws.readyState !== 1) return
    ws.send(JSON.stringify({ state: state(), variant: pendingVariant, save: dirty ? saved : undefined }))
    pendingVariant = undefined
    dirty = false
  }
  ws.onopen = heartbeat
  ws.onclose = () => {
    $('live').textContent = 'Offline'
    $('live').className = ''
    setTimeout(connect, 1600)
  }
  ws.onmessage = async (e) => {
    const packet = JSON.parse(e.data)
    if (packet.saved) {
      saved = packet.saved
      bookmarks()
    }
    if (packet.error) message(packet.error)
    if (!loading && packet.revision && packet.revision !== revision) load(side)
    const ok = !packet.error && !packet.building && packet.revision === revision && ready()
    $('live').textContent = packet.error || fault ? 'Error' : ok ? 'Live' : model ? 'Updating' : 'Loading'
    $('live').className = ok ? 'ready' : ''
    if (ok && !$('message').hidden) message()
    if (packet.command) {
      try {
        if (loading || packet.building || packet.revision !== revision || packet.error)
          throw Error(packet.error || 'Waiting for current revision')
        if (packet.command.action === 'capture') ws.send(await capture())
        else {
          await set(packet.command.value)
          if (fault) throw Error(fault)
          try {
            await verifyFrame()
          } catch (error) {
            fail(error)
            throw error
          }
          ws.send(JSON.stringify(state()))
        }
      } catch (e) {
        ws.send(JSON.stringify({ error: e.message }))
      }
    }
    setTimeout(heartbeat, 250)
  }
}
for (const b of all('[data-tool]')) b.onclick = () => toolMode(b.dataset.tool)
for (const b of all('[data-panel]')) b.onclick = () => panel($(b.dataset.panel).hidden ? b.dataset.panel : null)
for (const b of all('[data-mode]'))
  b.onclick = () => {
    mode = b.dataset.mode
    visibility()
  }
for (const b of all('[data-view]'))
  b.onclick = () => position({ ...pose(), direction: directions[b.dataset.view] })
for (const id of ['rotation', 'exposure', 'shadow']) $(id).oninput = () => lighting()
$('projection').onclick = () =>
  position({ ...pose(), projection: camera.isOrthographicCamera ? 'perspective' : 'ortho' })
$('compare').onclick = () => load(1 - side)
$('close').onclick = () => panel(null)
$('filter').oninput = tree
$('show').onclick = () => {
  hidden.clear()
  visibility()
}
$('save').onclick = () => {
  saved.views.push({ name: $('label').value.trim() || 'View ' + (saved.views.length + 1), camera: pose() })
  dirty = true
  $('label').value = ''
  bookmarks()
}
$('focus').onclick = focus
$('fit').onclick = () => {
  toolMode('select')
  fit()
}
$('fullscreen').onclick = () =>
  document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()
$('capture').onclick = async () => {
  try {
    const a = document.createElement('a')
    a.href = URL.createObjectURL(await capture())
    a.download = model.name + '-' + mode + '.png'
    a.click()
    setTimeout(() => URL.revokeObjectURL(a.href), 3000)
  } catch (e) {
    fail(e)
  }
}
document.onkeydown = (e) => {
  if (e.metaKey || e.ctrlKey || e.altKey || e.target.tagName === 'INPUT') return
  const action = {
    v: () => toolMode('select'),
    r: () => toolMode('region'),
    m: () => toolMode('measure'),
    f: focus,
    o: () => panel('objects'),
    home: () => $('fit').click(),
    escape: () => toolMode('select'),
  }[e.key.toLowerCase()]
  if (action) {
    e.preventDefault()
    action()
  }
}
async function init() {
  renderer = await createRenderer(canvas, fail)
  $('engine').textContent = 'WebGPU'
  resize()
  lighting()
  window.addEventListener('resize', resize)
  message('Preparing geometry…')
  connect()
}
init().catch(fail)
