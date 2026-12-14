export function run(describe, expect, it, transform, parse, render, dirname, readFile, resolve) {

    describe('resolve a path against a url directory', function () {

        it('keeps the scheme and the authority #1', function () {
            expect(resolve('fonts/a.woff2', 'https://cdn.example.com/css/')).deep.equals({
                absolute: 'https://cdn.example.com/css/fonts/a.woff2',
                relative: 'fonts/a.woff2'
            });
        });

        it('directory without a trailing slash #2', function () {
            expect(resolve('fonts/a.woff2', 'https://cdn.example.com/css')).deep.equals({
                absolute: 'https://cdn.example.com/css/fonts/a.woff2',
                relative: 'fonts/a.woff2'
            });
        });

        it('parent directory, never above the origin #3', function () {
            expect(resolve('../a.woff2', 'https://cdn.example.com/css/')).deep.equals({
                absolute: 'https://cdn.example.com/a.woff2',
                relative: '../a.woff2'
            });
            expect(resolve('../../../a.woff2', 'https://cdn.example.com/css/').absolute).equals('https://cdn.example.com/a.woff2');
        });

        it('root relative path #4', function () {
            expect(resolve('/a.woff2', 'https://cdn.example.com/css/')).deep.equals({
                absolute: 'https://cdn.example.com/a.woff2',
                relative: '../a.woff2'
            });
        });

        it('protocol relative url, the query and the fragment are kept #5', function () {
            expect(resolve('a.woff2?v=1#x', '//cdn.example.com/css/')).deep.equals({
                absolute: '//cdn.example.com/css/a.woff2?v=1#x',
                relative: 'a.woff2?v=1#x'
            });
        });

        it('origin without a path #6', function () {
            expect(resolve('a.woff2', 'https://cdn.example.com')).deep.equals({
                absolute: 'https://cdn.example.com/a.woff2',
                relative: 'a.woff2'
            });
        });

        it('url cwd #7', function () {
            expect(resolve('b.css', 'x/y', 'https://cdn.example.com/c').absolute).equals('https://cdn.example.com/c/b.css');
        });

        it('urls and local paths are unchanged #8', function () {
            expect(resolve('https://a.b/c.css', '/x').absolute).equals('https://a.b/c.css');
            expect(resolve('a.css', '/x/y')).deep.equals({absolute: '/x/y/a.css', relative: 'a.css'});
        });
    });
}
