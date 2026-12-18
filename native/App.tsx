import {
  AudioPlayer,
  Image,
  Scroll,
  Text,
  Video,
  type VideoRef,
  View,
  batch,
  cleanup,
  computed,
  mount,
  platform,
  signal,
  windowSize,
} from 'nsh';
import { Input } from 'nsh/base';
import { Window } from 'nsh/desktop';
import photo from './media/grapefruit-slice-332-332.jpg';
import movie from './media/flower.mp4';
import sound from './media/t-rex-roar.mp3';

const ink = '#172622',
  dim = '#50615E',
  teal = '#00675F',
  pale = '#E1F4EE',
  line = '#DAE4E1';
const row = { flexDirection: 'row', alignItems: 'center' } as const;
const tab = {
  ...row,
  minHeight: 44,
  justifyContent: 'center',
  borderRadius: 10,
  paddingHorizontal: 14,
  cursor: 'pointer',
} as const;
const focus = { outlineWidth: 2, outlineColor: teal } as const;
const label = { fontSize: 15, fontWeight: 600, color: ink } as const;
const meta = { fontSize: 14, color: dim } as const;
const members = ['爸爸', '外婆', '访客'];
const media = ['照片', '视频', '录音'];
const names = ['一片西柚', '花开的时候', '听听这是谁'];
const scopes = ['这张照片', '这段视频', '这段录音'];
type Message = { id: number; target: string; author: string; body: string; when: string; reply?: string };
const history: Message[] = [
  { id: 1, target: 'qbb/record', author: '爸爸', body: '这天真开心。', when: '4 月 12 日' },
  { id: 2, target: 'qbb/record', author: '外婆', body: '我也记得那天。', when: '4 月 13 日', reply: '爸爸' },
  { id: 3, target: 'qbb/0', author: '爸爸', body: '这一片是我切的。', when: '时间未知' },
  { id: 4, target: 'nas/record', author: '外婆', body: '第一次尝西柚。', when: '4 月 12 日' },
];

function Listen() {
  const playing = signal(false);
  const time = signal(0);
  const failed = signal(false);
  let player: AudioPlayer | undefined;
  cleanup(() => player?.dispose());
  async function toggle() {
    try {
      if (!player) {
        player = new AudioPlayer(sound);
        player.on('progress', (e) => time.set(e.currentTime));
        player.on('end', () => {
          playing.set(false);
          time.set(0);
        });
        player.on('error', () => {
          playing.set(false);
          failed.set(true);
        });
      }
      if (playing()) {
        player.pause();
        playing.set(false);
        return;
      }
      if (player.state === 'ended') player.seek(0);
      await player.play();
      playing.set(true);
      failed.set(false);
    } catch {
      playing.set(false);
      failed.set(true);
    }
  }
  return (
    <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center', gap: 14 }}>
      <Text style={{ ...label, fontSize: 20 }}>听听这是谁</Text>
      <View style={{ ...row, gap: 4 }}>
        <Each of={[5, 8, 17, 33, 28, 40, 19, 34, 42, 30, 16, 26, 22, 37, 23, 12, 20, 11, 8, 5]}>
          {(h, i) => (
            <View
              style={{
                width: 4,
                height: h(),
                borderRadius: 2,
                backgroundColor: time() * 10 > i() ? teal : '#97BAB0',
              }}
            />
          )}
        </Each>
      </View>
      <View
        testID="listen"
        role="button"
        focusStyle={focus}
        style={{ ...tab, backgroundColor: teal }}
        onPress={toggle}
      >
        <Text style={{ ...label, color: '#FFFFFF' }}>{playing() ? '暂停' : '播放录音'} · 2 秒</Text>
      </View>
      <If when={failed()}>
        <Text style={meta}>录音未能播放，请重试</Text>
      </If>
    </View>
  );
}

function Clip() {
  const paused = signal(true),
    progress = signal(0),
    ended = signal(false),
    failed = signal(false);
  let player!: VideoRef;
  function toggle() {
    if (ended()) {
      player.seek(0);
      ended.set(false);
      progress.set(0);
    }
    paused.set(!paused());
  }
  return (
    <View style={{ flex: 1 }}>
      <Video
        src={movie}
        ref={player}
        testID="movie"
        paused={paused()}
        controls={false}
        onEnd={() => {
          paused.set(true);
          ended.set(true);
          progress.set(5);
        }}
        onProgress={(e) => progress.set(e.currentTime)}
        onError={() => failed.set(true)}
        style={{ flex: 1 }}
      />
      <View style={{ ...row, paddingHorizontal: 10, gap: 10, backgroundColor: ink }}>
        <If
          when={failed()}
          else={
            <View
              testID="play-movie"
              role="button"
              focusStyle={focus}
              style={{ ...tab, paddingHorizontal: 6 }}
              onPress={toggle}
            >
              <Text style={{ ...label, color: '#FFFFFF' }}>
                {ended() ? '重新播放' : paused() ? '播放视频' : '暂停视频'}
              </Text>
            </View>
          }
        >
          <Text style={{ ...meta, color: '#FFFFFF' }}>当前设备无法播放这段视频</Text>
        </If>
        <View style={{ flex: 1, height: 3, backgroundColor: '#536561', borderRadius: 2, overflow: 'hidden' }}>
          <View
            style={{ height: 3, width: `${Math.min(100, progress() * 20)}%`, backgroundColor: '#81DDC8' }}
          />
        </View>
        <Text style={{ ...meta, color: '#FFFFFF' }}>0:0{Math.floor(progress())} / 0:05</Text>
      </View>
    </View>
  );
}

function Preview() {
  const wide = () => windowSize().width >= 780;
  const small = () => windowSize().height < 695;
  const actor = signal(0),
    selected = signal(0),
    archive = signal(false),
    whole = signal(false);
  const messages = signal<Message[]>(history);
  const reply = signal<Message | null>(null);
  const drafts = signal<Record<string, string>>({});
  const guest = () => actor() === 2;
  const target = computed(() => `${archive() ? 'nas' : 'qbb'}/${whole() ? 'record' : selected()}`);
  const draftKey = () => `${actor()}/${target()}`;
  const text = () => drafts()[draftKey()] || '';
  const thread = computed(() => (guest() ? [] : messages().filter((m) => m.target === target())));
  const writer = () => members[actor()];
  const setText = (value: string) => drafts.set({ ...drafts(), [draftKey()]: value });
  function choose(index: number) {
    if ((guest() || archive()) && index !== 0) return;
    batch(() => {
      selected.set(index);
      whole.set(false);
      reply.set(null);
    });
  }
  function changeUser(index: number) {
    batch(() => {
      actor.set(index);
      reply.set(null);
      if (guest()) {
        archive.set(false);
        choose(0);
      }
    });
  }
  function send() {
    const body = text().trim();
    if (guest() || !body) return;
    const parent = reply();
    if (parent && parent.target !== target()) return;
    const message = {
      id: messages().length + 1,
      target: target(),
      author: writer(),
      body,
      when: '刚刚',
      reply: parent?.author,
    };
    batch(() => {
      messages.update((current) => [message, ...current]);
      setText('');
      reply.set(null);
    });
  }
  return (
    <View
      class="flex-1 pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)] pr-[env(safe-area-inset-right)]"
      style={{ backgroundColor: '#FFFFFF' }}
    >
      <View
        style={{
          ...row,
          justifyContent: 'space-between',
          paddingHorizontal: wide() ? 28 : 12,
          paddingVertical: wide() ? 18 : 6,
          borderBottomWidth: 1,
          borderColor: line,
        }}
      >
        <Text style={{ ...label, fontWeight: 700, fontSize: wide() ? 23 : 18 }}>家庭空间</Text>
        <View style={{ ...row, gap: 2 }}>
          <Each of={members}>
            {(member, i) => (
              <View
                testID={`user-${i()}`}
                role="button"
                focusStyle={focus}
                style={{
                  ...tab,
                  paddingHorizontal: wide() ? 16 : 9,
                  backgroundColor: actor() === i() ? pale : '#FFFFFF',
                }}
                onPress={() => changeUser(i())}
              >
                <Text style={{ ...label, color: actor() === i() ? teal : dim }}>{member()}</Text>
              </View>
            )}
          </Each>
        </View>
      </View>
      <View style={{ flex: 1, flexDirection: wide() ? 'row' : 'column', minHeight: 0 }}>
        <View
          style={{
            flex: wide() ? 1.35 : undefined,
            padding: wide() ? 26 : 12,
            gap: wide() ? 16 : 6,
            backgroundColor: '#F2F6F5',
          }}
        >
          <View style={{ ...row, justifyContent: 'space-between' }}>
            <View style={{ gap: 4, flex: 1 }}>
              <Text style={{ ...label, fontSize: wide() ? 26 : 19 }}>
                {guest() ? names[0] : archive() ? '尝试新口味' : '周末小记'}
              </Text>
              <Text style={meta}>
                {guest()
                  ? '仅这张照片可见'
                  : `2025 年 4 月 12 日 · ${archive() ? '极空间备份' : '亲宝宝精选'}`}
              </Text>
            </View>
            <If when={!guest()}>
              <View
                testID="source"
                role="button"
                focusStyle={focus}
                style={{ ...tab, paddingHorizontal: 6 }}
                onPress={() =>
                  batch(() => {
                    archive.set(!archive());
                    choose(0);
                  })
                }
              >
                <Text style={{ ...label, color: teal }}>{archive() ? '看精选' : '看备份'}</Text>
              </View>
            </If>
          </View>
          <View
            style={{
              flex: wide() ? 1 : undefined,
              height: wide() ? undefined : small() ? 145 : 216,
              borderRadius: 12,
              overflow: 'hidden',
              backgroundColor: selected() === 1 ? '#0D1513' : '#E5EEEB',
            }}
          >
            <If when={selected() === 0}>
              <Image
                src={photo}
                accessibilityLabel="切开的西柚"
                style={{ width: '100%', height: '100%', objectFit: 'contain' }}
              />
            </If>
            <If when={selected() === 1}>
              <Clip />
            </If>
            <If when={selected() === 2}>
              <Listen />
            </If>
          </View>
          <If when={!guest() && !archive()}>
            <View style={{ ...row, alignSelf: 'center', gap: 8 }}>
              <Each of={media}>
                {(item, i) => (
                  <View
                    role="button"
                    testID={`media-${i()}`}
                    focusStyle={focus}
                    style={{ ...tab, backgroundColor: selected() === i() ? ink : 'transparent' }}
                    onPress={() => choose(i())}
                  >
                    <Text style={{ ...label, color: selected() === i() ? '#FFFFFF' : dim }}>{item()}</Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
        </View>
        <View
          style={{
            flex: 1,
            minHeight: 0,
            paddingHorizontal: wide() ? 24 : 15,
            paddingTop: wide() ? 26 : 6,
            paddingBottom: 12,
            gap: 9,
          }}
        >
          <If
            when={guest()}
            else={
              <View style={{ flex: 1, minHeight: 0, gap: 12 }}>
                <View style={{ ...row, gap: 4, borderBottomWidth: 1, borderColor: line, paddingBottom: 8 }}>
                  <Each of={[false, true]}>
                    {(all, i) => (
                      <View
                        testID={`scope-${i()}`}
                        role="button"
                        focusStyle={focus}
                        style={{ ...tab, backgroundColor: whole() === all() ? pale : '#FFFFFF' }}
                        onPress={() => {
                          whole.set(all());
                          reply.set(null);
                        }}
                      >
                        <Text style={{ ...label, color: whole() === all() ? teal : dim }}>
                          {all() ? (archive() ? '成长日' : '整条记录') : scopes[selected()]}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
                <Scroll style={{ flex: 1, minHeight: 0 }}>
                  <If when={!thread().length}>
                    <Text style={{ ...meta, fontSize: 16, paddingVertical: 18 }}>
                      还没有留言，来说说你记得的事吧。
                    </Text>
                  </If>
                  <Each of={thread()} key={(m) => m.id}>
                    {(m) => (
                      <View style={{ gap: 6, paddingVertical: 12, borderBottomWidth: 1, borderColor: line }}>
                        <View style={{ ...row, gap: 8 }}>
                          <Text style={label}>
                            {m().author}
                            {m().reply ? ` 回复 ${m().reply}` : ''}
                          </Text>
                          <Text style={{ ...meta, flex: 1 }}>{m().when}</Text>
                          <View
                            role="button"
                            testID={`reply-${m().id}`}
                            focusStyle={focus}
                            style={{ ...tab, paddingHorizontal: 6 }}
                            onPress={() => reply.set(m())}
                          >
                            <Text style={{ ...label, color: teal }}>回复</Text>
                          </View>
                        </View>
                        <Text style={{ fontSize: 18, color: ink, lineHeight: 27 }}>{m().body}</Text>
                      </View>
                    )}
                  </Each>
                </Scroll>
                <If when={reply()}>
                  <View style={{ ...row, justifyContent: 'space-between' }}>
                    <Text style={meta}>回复 {reply()?.author}</Text>
                    <Text onPress={() => reply.set(null)} style={{ ...label, color: teal }}>
                      取消回复
                    </Text>
                  </View>
                </If>
                <View style={{ ...row, gap: 8 }}>
                  <Input
                    testID="comment"
                    accessibilityLabel="写留言"
                    placeholder="写一句留言"
                    value={text()}
                    onChange={(e) => setText(e.value)}
                    onSubmit={send}
                    maxLength={500}
                    style={{
                      flex: 1,
                      height: 48,
                      fontSize: 17,
                      color: ink,
                      placeholderColor: dim,
                      paddingHorizontal: 12,
                      borderRadius: 9,
                      backgroundColor: '#F2F6F5',
                    }}
                  />
                  <View
                    testID="send"
                    role="button"
                    focusStyle={focus}
                    style={{ ...tab, height: 48, backgroundColor: text().trim() ? teal : '#E8EEEC' }}
                    onPress={send}
                  >
                    <Text style={{ ...label, color: text().trim() ? '#FFFFFF' : dim }}>发送</Text>
                  </View>
                </View>
              </View>
            }
          >
            <View style={{ flex: 1, justifyContent: 'center', gap: 12 }}>
              <Text style={{ ...label, fontSize: 20 }}>访客仅可预览照片</Text>
              <Text style={{ ...meta, fontSize: 16 }}>切换到家人身份，可以查看留言和回复。</Text>
            </View>
          </If>
          <Text style={{ ...meta, fontSize: 13 }}>本机体验 · 使用示例内容，关闭后不保留留言</Text>
        </View>
      </View>
    </View>
  );
}

mount(() =>
  platform.desktop ? (
    <Window
      id="main"
      title="家庭空间预览"
      defaultSize={{ width: 1050, height: 700 }}
      minSize={{ width: 820, height: 550 }}
    >
      <Preview />
    </Window>
  ) : (
    <Preview />
  ),
);
