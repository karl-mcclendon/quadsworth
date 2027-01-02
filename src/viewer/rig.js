import { T } from './studio.js'

const axes = ['position', 'normal', 'tangent', '_qw_axis']
const rests = new WeakMap()

export async function fetchIndices(records, rig, fetchData) {
  if (!rig) return
  let index = 0
  async function next() {
    while (index < records.length) {
      const record = records[index++]
      const id = rig.indices[record.ranges[0].material]
      const response = await fetchData(id)
      record.ids = new Uint32Array(await response.arrayBuffer())
      if (record.ids.length !== record.mesh.geometry.attributes.position.count)
        throw Error('Rig vertex count differs from rendered mesh')
    }
  }
  await Promise.all(Array.from({ length: 4 }, next))
}

export async function poseData(rig, name, fetchData) {
  if (name === 'Rest') return null
  const response = await fetchData(rig.frames[name])
  const data = new Float32Array(await response.arrayBuffer())
  if (data.length !== rig.vertices * 12) throw Error('Incomplete rig pose')
  return data
}

function transform(v, m, position) {
  const { x, y, z } = v
  return v.set(
    x * m[0] + y * m[3] + z * m[6] + (position ? m[9] * 0.001 : 0),
    x * m[1] + y * m[4] + z * m[7] + (position ? m[10] * 0.001 : 0),
    x * m[2] + y * m[5] + z * m[8] + (position ? m[11] * 0.001 : 0),
  )
}

export function deform(records, matrices, box) {
  box.makeEmpty()
  const v = new T.Vector3()
  for (const { mesh, ranges, ids } of records) {
    const g = mesh.geometry
    const attrs = g.attributes
    if (matrices && !rests.has(g)) {
      rests.set(g, axes.filter((key) => attrs[key]).map((key) => [key, attrs[key].clone()]))
    }
    const rest = rests.get(g)
    if (rest) {
      if (!matrices) {
        for (const [key, a] of rest) attrs[key].array.set(a.array)
      } else {
        for (let i = 0; i < attrs.position.count; i++) {
          const start = ids[i] * 12
          const m = matrices.subarray(start, start + 12)
          for (const [key, a] of rest) {
            if (key === 'position') v.fromArray(m, 9).multiplyScalar(0.001)
            else transform(v.fromBufferAttribute(a, i), m, false).normalize()
            attrs[key].setXYZ(i, v.x, v.y, v.z)
          }
        }
      }
      for (const [key] of rest) attrs[key].needsUpdate = true
      g.computeBoundingSphere()
      g.computeBoundingBox()
    }
    for (const r of ranges) {
      if (rest) {
        r.bounds.makeEmpty()
        for (let i = r.first * 3; i < (r.first + r.count) * 3; i++) {
          r.bounds.expandByPoint(v.fromBufferAttribute(attrs.position, g.index ? g.index.getX(i) : i))
        }
      }
      box.union(r.bounds)
    }
  }
}

export function drawBones(svg, rig, matrices, camera, width, height) {
  const points = rig.joints.map(({ position_mm }, i) => {
    const p = new T.Vector3().fromArray(position_mm).multiplyScalar(0.001)
    if (matrices) transform(p, matrices[i], true)
    p.project(camera)
    return [(1 + p.x) * width / 2, (1 - p.y) * height / 2]
  })
  let path = ''
  let dots = ''
  for (const [i, [x, y]] of points.entries()) {
    const parent = rig.parents[i]
    if (parent !== null) path += 'M' + points[parent].join(' ') + 'L' + x + ' ' + y
    dots += 'M' + x + ' ' + y + 'h0'
  }
  svg.children[0].setAttribute('d', path)
  svg.children[1].setAttribute('d', dots)
}
