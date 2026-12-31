import assert from 'node:assert/strict'
import { T, directions, fitSpan, radiusOf, placeCamera, renderScene, viewSpan } from '../website/studio.js'

const box = new T.Box3(new T.Vector3(-1, 0, -0.25), new T.Vector3(1, 2, 0.25))
const center = box.getCenter(new T.Vector3())
const radius = radiusOf(box)

for (const [width, height] of [[1200, 650], [375, 760]]) {
  const aspect = width / height
  for (const direction of Object.values(directions)) {
    const span = fitSpan(box, direction, width, height)
    assert(Number.isFinite(span) && span > 0)
    for (const camera of [new T.OrthographicCamera(), new T.PerspectiveCamera(30, aspect)]) {
      placeCamera(camera, center, new T.Vector3(...direction).normalize(), span, aspect, radius)
      camera.lookAt(center)
      assert(Math.abs(viewSpan(camera, center) - span) < 1e-6)
      const renderer = {
        render(scene, current) {
          const depth = current.position.distanceTo(center)
          assert(current.near > 0 && current.near <= depth - radius + 1e-6)
          assert(current.far >= depth + radius - 1e-6)
          assert(current.far / current.near < 100)
        },
      }
      renderScene(renderer, null, camera, center, radius, center)
      camera.position.lerp(center, 0.99)
      renderScene({ render() {} }, null, camera, center, radius, center)
      assert(camera.near >= 0 && camera.far > camera.near)
      if (camera.isPerspectiveCamera) assert(camera.near > 0 && camera.near < camera.position.distanceTo(center))
    }
  }
}
