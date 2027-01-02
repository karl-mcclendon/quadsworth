import { createRequire } from 'node:module'
import { gzipSync } from 'node:zlib'
import { copyFileSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = dirname(dirname(fileURLToPath(import.meta.url)))
const target = join(root, 'src', 'viewer')
const { build } = createRequire(join(process.cwd(), 'package.json'))('esbuild')
const finiteSheen = {
  name: 'finite-sheen-visibility',
  setup(builder) {
    builder.onLoad({ filter: /three\.webgpu\.js$/ }, ({ path }) => {
      const source = readFileSync(path, 'utf8')
      const denominator = 'float( 4.0 ).mul( dotNL.add( dotNV ).sub( dotNL.mul( dotNV ) ) )'
      const pieces = source.split(denominator)
      if (pieces.length !== 2) throw Error('Review V_Neubelt in the Three.js WebGPU bundle')
      return { contents: pieces.join(denominator + '.max( 0.0001 )') }
    })
  },
}
const result = await build({
  plugins: [finiteSheen],
  stdin: {
    contents: `
    export {WebGPURenderer, Scene, PerspectiveCamera, OrthographicCamera, Vector2, Vector3, Box3,
      DirectionalLight, HemisphereLight, Raycaster, MeshBasicMaterial, MeshNormalMaterial,
      MeshPhysicalNodeMaterial, PhysicalLightingModel, MeshStandardMaterial, DoubleSide, PCFShadowMap, ACESFilmicToneMapping, Matrix3, LoadingManager} from 'three/webgpu'
    export {bitangentView, normalView, positionViewDirection, diffuseColor, materialSpecularIntensity,
      roughness, vec3, texture, wgslFn, attribute, tangentView, modelViewMatrix, materialRoughness, materialNormal, materialColor, float} from 'three/tsl'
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
