import { expect, open, test } from 'nsh/test';

for (const platform of ['macos', 'windows', 'ios', 'android'] as const) {
  test(`${platform} · 同一条记录下三项媒体各有独立讨论`, async () => {
    const desktop = platform === 'macos' || platform === 'windows';
    const app = await open('./App.tsx', {
      platform,
      width: desktop ? 1050 : 375,
      height: desktop ? 700 : 812,
    });
    expect(app.texts()).toContain('这一片是我切的。');
    await app.type('id:comment', '给照片的留言');
    await app.press('id:media-1');
    expect(app.shows('id:movie')).toBe(true);
    await app.type('id:comment', '花开了');
    await app.press('id:send');
    expect(app.texts()).toContain('花开了');
    await app.press('id:media-2');
    expect(app.shows('id:listen')).toBe(true);
    expect(app.shows('花开了')).toBe(false);
    await app.type('id:comment', '听出来了');
    await app.submit('id:comment');
    expect(app.texts()).toContain('听出来了');
    await app.press('id:media-0');
    await app.press('id:send');
    expect(app.texts()).toContain('给照片的留言');
    await app.press('id:user-1');
    await app.press('id:media-1');
    expect(app.texts()).toContain('花开了');
    await app.press('id:reply-5');
    await app.type('id:comment', '好漂亮');
    await app.press('id:send');
    await app.press('id:user-0');
    expect(app.texts()).toContain('外婆 回复 爸爸');
    expect(app.texts()).toContain('好漂亮');
    await app.press('id:scope-1');
    expect(app.texts()).toContain('这天真开心。');
    expect(app.shows('好漂亮')).toBe(false);
  });
}

test('照片字节相同，另一来源的成长日与受限访客仍独立', async () => {
  const app = await open('./App.tsx', { platform: 'ios', width: 320, height: 640 });
  await app.press('id:source');
  expect(app.shows('这一片是我切的。')).toBe(false);
  await app.press('id:scope-1');
  expect(app.texts()).toContain('第一次尝西柚。');
  await app.press('id:user-2');
  expect(app.shows('第一次尝西柚。')).toBe(false);
  expect(app.shows('id:source')).toBe(false);
  expect(app.shows('id:comment')).toBe(false);
  expect(app.shows('id:media-1')).toBe(false);
  await app.press('id:user-1');
  expect(app.texts()).toContain('这一片是我切的。');
});
