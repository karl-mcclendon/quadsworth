const get = (id) => document.getElementById(id)
const frame = get('model')
const canvas = get('scene')
const poster = get('poster')
const studio = get('studio')
const statusText = get('status')
const modes = [...frame.querySelectorAll('[data-mode]')]
const views = [...frame.querySelectorAll('[data-view]')]
const home = get('home')
const expand = get('enlarge')
const slot = frame.parentNode
const projection = get('projection')
const source = document.querySelector('[download]')

async function readModel() {
  const response = await fetch(source.href)
  if (!response.ok) throw Error('Could not download model')
  let bytes = 0
  const progress = new TransformStream({
    transform(chunk, controller) {
      bytes += chunk.length
      const message = 'Loading · ' + Math.ceil(bytes / 1e6) + ' MB'
      if (statusText.textContent !== message) statusText.textContent = message
      controller.enqueue(chunk)
    },
  })
  const data = await new Response(
    response.body.pipeThrough(progress).pipeThrough(new DecompressionStream('gzip')),
  ).arrayBuffer()
  statusText.textContent = 'Preparing materials…'
  return data
}

function viewer() {
  if (!navigator.gpu) {
    statusText.textContent = '3D requires WebGPU'
    return
  }
  let mode = 'studio',
    view = 'portrait',
    ortho = true
  let active, starting, failed, drag, camera, controls
  let turn = 0,
    tilt = 0,
    zoom = 1
  function fail(error) {
    failed = true
    statusText.textContent = 'Unable to load 3D. Reload to retry.'
    if (studio.open) studio.close()
    frame.classList.remove('interactive')
    poster.hidden = false
    canvas.hidden = true
    console.error(error)
  }

  async function load() {
    statusText.textContent = 'Starting WebGPU…'
    const {
      T,
      createRenderer,
      parseModel,
      createLighting,
      radiusOf,
      placeCamera,
      materialFor,
      directions,
      fitSpan,
      viewSpan,
      renderScene,
    } = await import('./studio.js')
    const renderer = await createRenderer(canvas, fail)
    const scene = new T.Scene()
    const lights = createLighting(scene)
    const root = await parseModel(await readModel())
    if (failed) return
    scene.add(root)
    const meshes = []
    root.traverse((mesh) => {
      if (mesh.isMesh) meshes.push(mesh)
    })
    const box = new T.Box3().setFromObject(root)
    const center = box.getCenter(new T.Vector3())
    const angles = { ...directions, portrait: [0.59, -0.055, 1] }
    const radius = radiusOf(box)
    let lastWidth, lastHeight
    let scheduled = false,
      ready = false

    function draw() {
      scheduled = false
      if (failed) return
      try {
        renderScene(renderer, scene, camera, center, radius, controls.target)
      } catch (error) {
        fail(error)
      }
    }
    function update() {
      if (!scheduled && ready) {
        scheduled = true
        requestAnimationFrame(draw)
      }
    }
    function lighting() {
      lights.update(renderer, meshes, center, radius, {
        size: Number(get('shadow').value),
        rotation: Number(get('rotation').value),
        exposure: Number(get('exposure').value),
      })
      update()
    }
    function material() {
      for (const mesh of meshes) mesh.material = materialFor(mesh, mode)
      lights.refresh()
      update()
    }
    function position(keepPose = false) {
      const width = frame.clientWidth,
        height = frame.clientHeight
      if (!width || !height) return
      const aspect = width / height
      const portrait = view === 'portrait'
      const span =
        keepPose && controls
          ? viewSpan(camera, controls.target)
          : portrait
            ? 0.762 / Math.max(1, aspect)
            : fitSpan(box, angles[view], width, height)
      const target = portrait ? new T.Vector3(0.014, 1.634, 0.018) : center.clone()
      const direction = new T.Vector3(...angles[view]).normalize()
      if (keepPose && controls) {
        target.copy(controls.target)
        direction.subVectors(camera.position, target).normalize()
      } else if (portrait) {
        const right = new T.Vector3().crossVectors(cameraUp, direction).normalize()
        target.addScaledVector(new T.Vector3().crossVectors(direction, right), (0.762 - span) / 2)
      }
      controls?.dispose()
      lastWidth = width
      lastHeight = height
      renderer.setSize(width, height, false)
      camera = ortho ? new T.OrthographicCamera() : new T.PerspectiveCamera(30, aspect)
      placeCamera(camera, target, direction, span, aspect, radius)
      controls = new T.OrbitControls(camera, canvas)
      controls.target.copy(target)
      controls.zoomToCursor = true
      controls.enableZoom = controls.enablePan = studio.open
      controls.update()
      controls.addEventListener('change', update)
      update()
    }
    const cameraUp = new T.Vector3(0, 1, 0)
    function move(x, y, factor) {
      const offset = camera.position.clone().sub(controls.target)
      const theta = Math.atan2(offset.x, offset.z) - x
      const phi = Math.min(Math.PI - 0.01, Math.max(0.01, Math.acos(offset.y / offset.length()) - y))
      if (ortho) {
        camera.zoom = Math.min(30, Math.max(0.1, camera.zoom * factor))
        camera.updateProjectionMatrix()
      }
      camera.position
        .setFromSphericalCoords(offset.length() / (ortho ? 1 : factor), phi, theta)
        .add(controls.target)
      controls.update()
      update()
    }
    statusText.textContent = 'Rendering…'
    lighting()
    material()
    position()
    if (turn || tilt || zoom !== 1) move(turn, tilt, zoom)
    active = { lighting, material, position, move }
    drag = null
    const device = renderer.backend.device
    device.pushErrorScope('validation')
    draw()
    const [error] = await Promise.all([device.popErrorScope(), device.queue.onSubmittedWorkDone()])
    if (error) throw error
    if (failed) return
    ready = true
    update()

    new ResizeObserver(() => {
      if (lastWidth === frame.clientWidth && lastHeight === frame.clientHeight) return
      position()
    }).observe(frame)
    poster.hidden = true
    statusText.textContent = ''
    frame.querySelector('figcaption span').lastChild.textContent = 'Drag to rotate'
  }

  function activate() {
    if (!starting && !failed) starting = load().catch(fail)
  }
  function reset(next) {
    view = next
    turn = tilt = 0
    zoom = 1
    views.forEach((b) => b.setAttribute('aria-pressed', b.dataset.view === view))
    active?.position()
    activate()
  }
  function move(x, y, factor = 1) {
    if (active) active.move(x, y, factor)
    else {
      turn += x
      tilt += y
      zoom *= factor
      activate()
    }
  }
  modes.forEach(
    (b) =>
      (b.onclick = () => {
        mode = b.dataset.mode
        modes.forEach((button) => button.setAttribute('aria-pressed', button === b))
        active?.material()
        activate()
      }),
  )
  views.forEach((b) => (b.onclick = () => reset(b.dataset.view)))
  for (const id of ['rotation', 'exposure', 'shadow']) get(id).oninput = () => active?.lighting()
  projection.onclick = () => {
    ortho = !ortho
    projection.textContent = ortho ? 'Ortho' : 'Perspective'
    active?.position(true)
  }
  home.onclick = () => reset(studio.open ? 'front' : 'portrait')
  function toggleButton(open) {
    expand.querySelector('use').setAttribute('href', open ? '#close' : '#expand')
    expand.title = open ? 'Close viewer' : 'Expand model'
    expand.setAttribute('aria-label', expand.title)
  }
  expand.onclick = () => {
    if (studio.open) return studio.close()
    studio.append(frame)
    studio.showModal()
    toggleButton(true)
    reset('front')
    expand.focus({ preventScroll: true })
  }
  studio.onclose = () => {
    slot.append(frame)
    toggleButton(false)
    reset('portrait')
    expand.focus({ preventScroll: true })
  }
  studio.onclick = (e) => {
    if (e.target === studio) studio.close()
  }
  canvas.onpointerdown = (e) => {
    if (active || !e.isPrimary || e.button !== 0) return
    canvas.setPointerCapture(e.pointerId)
    drag = e
    if (e.pointerType !== 'touch') activate()
  }
  canvas.onclick = activate
  canvas.onlostpointercapture = () => (drag = null)
  canvas.onpointermove = (e) => {
    if (!drag || e.pointerId !== drag.pointerId) return
    const dx = e.clientX - drag.clientX,
      dy = e.clientY - drag.clientY
    if (!starting && Math.abs(dx) < 6) return
    const speed = (2 * Math.PI) / frame.clientHeight
    move(dx * speed, dy * speed)
    drag = e
  }
  canvas.onkeydown = (e) => {
    switch (e.key) {
      case 'ArrowRight':
        move(0.15, 0)
        break
      case 'ArrowLeft':
        move(-0.15, 0)
        break
      case 'ArrowUp':
        move(0, -0.15)
        break
      case 'ArrowDown':
        move(0, 0.15)
        break
      case 'Home':
        home.click()
        break
      case '+':
      case '=':
        move(0, 0, 1.1)
        break
      case '-':
        move(0, 0, 1 / 1.1)
        break
      default:
        return
    }
    e.preventDefault()
  }
  frame.classList.add('interactive')
}
const copy = get('copy')
copy.classList.add('ready')
copy.onclick = async () => {
  const prompt = get('prompt')
  const label = copy.querySelector('span')
  try {
    await navigator.clipboard.writeText(prompt.textContent)
    label.textContent = 'Copied!'
  } catch {
    getSelection().selectAllChildren(prompt)
    label.textContent = 'Selected for copying'
  }
  setTimeout(() => (label.textContent = 'Copy prompt'), 2500)
}

const detail = get('detail')
document.querySelectorAll('.requests details').forEach((row) => {
  row.ontoggle = () => {
    if (!row.open) return
    detail.src = row.dataset.image
    detail.alt = row.dataset.alt
  }
})
viewer()
