const canvas = document.querySelector('#scene')
const poster = document.querySelector('#poster')
const modes = document.querySelector('.modes')
const reset = document.querySelector('#reset')
const play = document.querySelector('#play')
const steps = [...document.querySelectorAll('.history li button')]
const controls = [canvas, modes, reset, play, document.querySelector('#hint')]

function display(active) {
  controls.forEach(element => element.hidden = !active)
  steps.forEach(button => button.disabled = !active)
  poster.hidden = active
}

function createProgram(gl) {
  const program = gl.createProgram()
  function attach(type, source) {
    const shader = gl.createShader(type)
    gl.shaderSource(shader, source)
    gl.compileShader(shader)
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader))
    gl.attachShader(program, shader)
    gl.deleteShader(shader)
  }
  attach(gl.VERTEX_SHADER, `#version 300 es
    layout(location=0) in vec3 position;
    layout(location=1) in vec3 normal;
    layout(location=2) in vec3 color;
    uniform vec2 scale;
    uniform vec3 angle;
    out vec3 N;
    out vec3 C;
    mat2 rotate(float a) {
      return mat2(cos(a),sin(a),-sin(a),cos(a));
    }
    vec3 orient(vec3 p) {
      p.zx = rotate(angle.x) * p.zx;
      p.yz = rotate(angle.y) * p.yz;
      p.xy = rotate(angle.z) * p.xy;
      return p;
    }
    void main() {
      vec3 p = orient(position - vec3(0.,.0035,0.));
      gl_Position = vec4(p.xy * scale, -p.z * 8., 1.);
      N = orient(normal);
      C = color;
    }`)
  attach(gl.FRAGMENT_SHADER, `#version 300 es
    precision highp float;
    in vec3 N;
    in vec3 C;
    uniform int mode;
    out vec4 result;
    void main() {
      if (mode == 3) { result = vec4(.10,.34,.29,1.); return; }
      if (mode == 2) { result = vec4(.88,.94,.90,1.); return; }
      vec3 n = normalize(N);
      vec3 light = normalize(vec3(-.6,.82,.65));
      vec3 base = mode == 1 ? vec3(.72,.69,.61) : C;
      float lambert = max(0.,dot(light,n));
      float rim = pow(1.-clamp(n.z,0.,1.),3.);
      float spec = pow(max(0.,dot(normalize(light + vec3(0.,0.,1.)),n)),42.);
      vec3 c = base * (vec3(.34,.37,.39) + lambert * vec3(.81,.76,.69) + n.y*.09);
      c += vec3(.95,.98,1.) * (spec * .22 + rim * .12);
      c += vec3(1.,.78,.44) * .33 * pow(max(0.,dot(n,normalize(vec3(1.,.3,-.12)))),5.);
      result = vec4(pow(c,vec3(1./2.2)),1.);
    }`)
  gl.linkProgram(program)
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program))
  gl.useProgram(program)
  return program
}

function loadParts(gl, data, recipe) {
  const end = 20 + new DataView(data).getUint32(12,true)
  const scene = JSON.parse(new TextDecoder().decode(new Uint8Array(data,20,end-20)))
  const order = recipe.map(edit => Object.values(edit)[0].name)
  const buffer = gl.createBuffer()
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
  gl.bufferData(gl.ARRAY_BUFFER, new Uint8Array(data, end+8), gl.STATIC_DRAW)
  const offset = accessor => scene.bufferViews[scene.accessors[accessor].bufferView].byteOffset
  return scene.meshes.map(mesh => {
    const index = order.indexOf(mesh.name)
    if (index < 0) throw Error('Recipe and model differ')
    const {attributes,indices} = mesh.primitives[0]
    const vao = gl.createVertexArray()
    gl.bindVertexArray(vao)
    for (const [loc,name] of ['POSITION','NORMAL','COLOR_0'].entries()) {
      gl.enableVertexAttribArray(loc)
      gl.vertexAttribPointer(loc,3,gl.FLOAT,false,0,offset(attributes[name]))
    }
    const triangles = new Uint32Array(data,end+8+offset(indices),scene.accessors[indices].count)
    const edges = new Uint32Array(triangles.length*2)
    for (let i=0; i<triangles.length; i+=3) {
      const a = triangles[i], b = triangles[i+1], c = triangles[i+2]
      edges.set([a,b,b,c,c,a],i*2)
    }
    const elements = gl.createBuffer()
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,elements)
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,triangles.byteLength+edges.byteLength,gl.STATIC_DRAW)
    gl.bufferSubData(gl.ELEMENT_ARRAY_BUFFER,0,triangles)
    gl.bufferSubData(gl.ELEMENT_ARRAY_BUFFER,triangles.byteLength,edges)
    return {vao,index,count:triangles.length}
  })
}

async function start() {
  const gl = canvas.getContext('webgl2',{antialias:true,alpha:true})
  if (!gl) return
  const [data,recipe] = await Promise.all([
    fetch('rocket.glb').then(r => r.arrayBuffer()),
    fetch('rocket.json').then(r => r.json())
  ])
  const program = createProgram(gl)
  const parts = loadParts(gl,data,recipe)
  const angle = gl.getUniformLocation(program,'angle')
  const scale = gl.getUniformLocation(program,'scale')
  const mode = gl.getUniformLocation(program,'mode')
  let yaw, pitch, roll, stage, timer, drag
  let style = 0, visible = []
  gl.enable(gl.DEPTH_TEST)
  gl.enable(gl.CULL_FACE)
  function draw() {
    const w = canvas.width, h = canvas.height
    const size = Math.min(h * (w/h < 1.25 ? 7.15 : 7.55),w*7.9)
    gl.viewport(0,0,w,h)
    gl.uniform2f(scale,2*size/w,2*size/h)
    gl.uniform3f(angle,yaw,pitch,roll)
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT)
    gl.uniform1i(mode,style)
    if (style === 2) {
      gl.enable(gl.POLYGON_OFFSET_FILL)
      gl.polygonOffset(1,1)
    }
    for (const part of visible) {
      gl.bindVertexArray(part.vao)
      gl.drawElements(gl.TRIANGLES,part.count,gl.UNSIGNED_INT,0)
    }
    if (style === 2) {
      gl.disable(gl.POLYGON_OFFSET_FILL)
      gl.uniform1i(mode,3)
      for (const part of visible) {
        gl.bindVertexArray(part.vao)
        gl.drawElements(gl.LINES,part.count*2,gl.UNSIGNED_INT,part.count*4)
      }
    }
  }
  function home() {
    yaw = -.38
    pitch = .14
    roll = -.39
    draw()
  }
  function show(index) {
    stage = index
    visible = parts.filter(p => p.index < [2,7,10,parts.length][index])
    const total = visible.reduce((n,p) => n + p.count/3,0)
    document.querySelector('#stats').textContent = visible.length+' parts · '+total.toLocaleString('en-US')+' triangles'
    steps.forEach((button,i) => i === index ? button.setAttribute('aria-current','step') : button.removeAttribute('aria-current'))
    draw()
  }
  function stop() {
    clearInterval(timer)
    timer = null
    play.querySelector('span').textContent = 'Replay'
    play.querySelector('path').setAttribute('d','M4 2v12l10-6Z')
  }
  play.onclick = () => {
    if (timer) return stop()
    show(0)
    play.querySelector('span').textContent = 'Stop'
    play.querySelector('path').setAttribute('d','M3 3h10v10H3Z')
    timer = setInterval(() => {
      show(stage+1)
      if (stage === steps.length-1) stop()
    },1350)
  }
  steps.forEach((button,i) => button.onclick = () => { stop(); show(i) })
  const choices = [...modes.querySelectorAll('button')]
  choices.forEach((button,i) => button.onclick = () => {
    choices.forEach(b => b.setAttribute('aria-pressed',String(b === button)))
    style = i
    draw()
  })
  reset.onclick = home
  canvas.onpointerdown = e => {
    if (!e.isPrimary || e.button !== 0) return
    canvas.setPointerCapture(e.pointerId)
    drag = e
  }
  canvas.onlostpointercapture = () => drag = null
  canvas.onpointermove = e => {
    if (!drag || e.pointerId !== drag.pointerId) return
    yaw += (e.clientX - drag.clientX)*.012
    pitch += (e.clientY - drag.clientY)*.012
    drag = e
    draw()
  }
  canvas.onkeydown = e => {
    switch (e.key) {
      case 'ArrowRight': yaw += .15; break
      case 'ArrowLeft': yaw -= .15; break
      case 'ArrowUp': pitch -= .15; break
      case 'ArrowDown': pitch += .15; break
      case 'Home': home(); break
      default: return
    }
    e.preventDefault()
    draw()
  }
  const observer = new ResizeObserver(() => {
    const ratio = Math.min(2,devicePixelRatio)
    canvas.width = Math.round(canvas.clientWidth*ratio)
    canvas.height = Math.round(canvas.clientHeight*ratio)
    draw()
  })
  canvas.addEventListener('webglcontextlost',e => {
    e.preventDefault()
    stop()
    observer.disconnect()
    display(false)
  },{once:true})
  canvas.addEventListener('webglcontextrestored',init,{once:true})
  display(true)
  observer.observe(canvas)
  home()
  show(3)
}

function init() {
  start().catch(error => {
    display(false)
    console.error(error)
  })
}
init()

if (navigator.clipboard?.writeText) {
  for (const button of document.querySelectorAll('.snippet button')) {
    const code = button.nextElementSibling
    button.hidden = false
    let timeout
    button.onclick = async () => {
      try {
        await navigator.clipboard.writeText(code.textContent)
        button.textContent = 'Copied'
      } catch {
        window.getSelection().selectAllChildren(code)
        button.textContent = 'Selected'
      }
      clearTimeout(timeout)
      timeout = setTimeout(() => button.textContent = 'Copy',2000)
    }
  }
}
