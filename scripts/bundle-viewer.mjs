import { createRequire } from 'node:module'
import { gzipSync } from 'node:zlib'
import { copyFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = dirname(dirname(fileURLToPath(import.meta.url)))
const target = join(root, 'src', 'viewer')
const { build } = createRequire(join(process.cwd(), 'package.json'))('esbuild')
const result = await build({
  stdin: {
    contents: `
    export {WebGPURenderer, Scene, PerspectiveCamera, OrthographicCamera, Vector2, Vector3, Box3,
      DirectionalLight, HemisphereLight, Raycaster, MeshBasicMaterial, MeshNormalMaterial,
      MeshPhysicalNodeMaterial, PhysicalLightingModel, MeshStandardMaterial, DoubleSide, PCFShadowMap, ACESFilmicToneMapping, Matrix3, LoadingManager} from 'three/webgpu'
    export {bitangentView, normalView, positionViewDirection, diffuseColor, materialSpecularIntensity,
      roughness, vec3, texture, wgslFn} from 'three/tsl'
    export {OrbitControls} from 'three/addons/controls/OrbitControls.js'
    export {GLTFLoader} from 'three/addons/loaders/GLTFLoader.js'
  `,
    resolveDir: process.cwd(),
  },
  bundle: true,
  minify: true,
  format: 'esm',
  target: 'es2022',
  write: false,
  legalComments: 'inline',
})
writeFileSync(join(target, 'three.js.gz'), gzipSync(result.outputFiles[0].contents, { level: 9 }))
copyFileSync('node_modules/three/LICENSE', join(target, 'THREE-LICENSE'))
