// openapi-typescript (`pnpm gen:api`) uses the compiler API of TypeScript 5, which the
// app's TypeScript 7 does not have. It asks for it as a peer dependency, which would
// resolve to the app's copy, so it is turned into a dependency of its own.
function readPackage(pkg) {
  if (pkg.name === "openapi-typescript") {
    delete pkg.peerDependencies.typescript;
    pkg.dependencies.typescript = "^5.9.3";
  }
  return pkg;
}

module.exports = { hooks: { readPackage } };
