import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import io.netty.channel.ChannelFutureListener;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.Set;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.advancements.CriterionTriggerInstance;
import net.minecraft.advancements.triggers.CriterionTrigger;
import net.minecraft.commands.Commands;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.game.ClientboundRecipeBookAddPacket;
import net.minecraft.network.protocol.game.ClientboundRecipeBookRemovePacket;
import net.minecraft.network.protocol.game.ClientboundRecipeBookSettingsPacket;
import net.minecraft.network.protocol.game.ClientboundUpdateRecipesPacket;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.PlayerAdvancements;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.stats.ServerRecipeBook;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.inventory.RecipeBookType;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.crafting.Recipe;
import net.minecraft.world.item.crafting.RecipeHolder;
import net.minecraft.world.item.crafting.RecipeManager;
import net.minecraft.world.item.crafting.RecipePropertySet;
import net.minecraft.world.item.crafting.display.RecipeDisplayEntry;
import net.minecraft.world.item.crafting.display.RecipeDisplayId;
import sun.misc.Unsafe;

/**
 * 让官方代码产出配方同步的包，一行一个 JSON 写到 stdout：
 *
 * <ul>
 *   <li>{@code update}：{@code ClientboundUpdateRecipesPacket} 的包体。官方的属性集是
 *       {@code Set.copyOf}、属性集表是 {@code toUnmodifiableMap}，迭代顺序每次启动都不一样；
 *       这里把同一批内容换成按物品 ID 升序、键按 {@code RECIPE_PROPERTY_SETS} 声明顺序的容器，
 *       再用官方的 {@code STREAM_CODEC} 编码。切石机表本来就有确定的顺序，原样编码。</li>
 *   <li>{@code display}：每个显示 ID 的 {@code RecipeDisplayEntry.STREAM_CODEC} 字节。</li>
 *   <li>{@code book}：官方 {@code ServerRecipeBook} 走一遍初始配方书、{@code addRecipes}、
 *       {@code removeRecipes}、再一遍初始配方书，抓下发给玩家的包。初始配方书的条目来自身份哈希
 *       集合，顺序随机，按显示 ID 排好再用官方编码。</li>
 * </ul>
 *
 * Official recipe sync packets, one JSON line each. Property sets and the initial book's
 * entries iterate in a different order every launch; they are put into a fixed order
 * (item id, the declaration order of {@code RECIPE_PROPERTY_SETS}, display id) and then
 * encoded with the official codecs.
 *
 * 参数：{@code --cases <配方书题数>}、{@code --seed <种子>}。
 */
public final class RecipeSyncOracle {
    private static final PrintStream OUT =
            new PrintStream(new FileOutputStream(FileDescriptor.out), false, StandardCharsets.UTF_8);
    private static final Unsafe UNSAFE = loadUnsafe();

    /** 键按官方 {@code RECIPE_PROPERTY_SETS} 声明的先后。要在 {@code Bootstrap} 之后取。 */
    private static List<ResourceKey<RecipePropertySet>> propertyOrder() {
        return List.of(
                RecipePropertySet.SMITHING_ADDITION,
                RecipePropertySet.SMITHING_BASE,
                RecipePropertySet.SMITHING_TEMPLATE,
                RecipePropertySet.FURNACE_INPUT,
                RecipePropertySet.BLAST_FURNACE_INPUT,
                RecipePropertySet.SMOKER_INPUT,
                RecipePropertySet.CAMPFIRE_INPUT,
                RecipePropertySet.BREWING_INPUTS,
                RecipePropertySet.BREWING_REAGENTS);
    }

    private static RecipeManager manager;
    private static RegistryAccess registries;

    public static void main(String[] args) throws Exception {
        int cases = 40;
        long seed = 20261203L;
        for (int i = 0; i < args.length; i++) {
            switch (args[i]) {
                case "--cases" -> cases = Integer.parseInt(args[++i]);
                case "--seed" -> seed = Long.parseLong(args[++i]);
                default -> throw new IllegalArgumentException("unknown argument " + args[i]);
            }
        }
        System.setOut(System.err);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        load();

        write(updateLine());
        int displays = 0;
        while (true) {
            RecipeManager.ServerDisplayInfo info = manager.getRecipeFromDisplay(new RecipeDisplayId(displays));
            if (info == null) {
                break;
            }
            JsonObject line = new JsonObject();
            line.addProperty("kind", "display");
            line.addProperty("id", displays);
            line.addProperty("recipe", info.parent().id().identifier().toString());
            line.addProperty("hex", encode(buffer -> RecipeDisplayEntry.STREAM_CODEC.encode(buffer, info.display())));
            write(line);
            displays++;
        }
        for (int index = 0; index < cases; index++) {
            write(bookLine(index, new Random(seed * 1_000_003L + index)));
        }
        JsonObject end = new JsonObject();
        end.addProperty("kind", "end");
        end.addProperty("displays", displays);
        end.addProperty("books", cases);
        write(end);
        OUT.flush();
        System.exit(0);
    }

    /** 和世界加载一样的流程，同 {@code RecipeOracle}。 */
    private static void load() throws Exception {
        PackRepository repository = ServerPacksSource.createVanillaTrustedRepository();
        repository.reload();
        repository.setSelected(List.of("vanilla"));
        try (CloseableResourceManager resources =
                new MultiPackResourceManager(PackType.SERVER_DATA, repository.openAllSelected())) {
            LayeredRegistryAccess<RegistryLayer> initial = RegistryLayer.createRegistryAccess();
            List<Registry.PendingTags<?>> staticTags =
                    TagLoader.loadTagsForExistingRegistries(resources, initial.getLayer(RegistryLayer.STATIC));
            RegistryAccess.Frozen context = initial.getAccessForLoading(RegistryLayer.WORLD);
            List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(context, staticTags);
            RegistryAccess.Frozen world = RegistryDataLoader
                    .load(resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool())
                    .join();
            LayeredRegistryAccess<RegistryLayer> layers = initial.replaceFrom(RegistryLayer.WORLD, world);
            ReloadableServerResources managers = ReloadableServerResources
                    .loadResources(resources, layers, staticTags, FeatureFlags.DEFAULT_FLAGS,
                            Commands.CommandSelection.DEDICATED, LevelBasedPermissionSet.GAMEMASTER,
                            ForkJoinPool.commonPool(), Runnable::run)
                    .get();
            managers.updateComponentsAndStaticRegistryTags();
            managers.getRecipeManager().finalizeRecipeLoading(FeatureFlags.DEFAULT_FLAGS);
            manager = managers.getRecipeManager();
            registries = layers.compositeAccess();
        }
    }

    @SuppressWarnings("unchecked")
    private static JsonObject updateLine() throws ReflectiveOperationException {
        Map<ResourceKey<RecipePropertySet>, RecipePropertySet> official = manager.getSynchronizedItemProperties();
        List<ResourceKey<RecipePropertySet>> order = propertyOrder();
        if (!official.keySet().equals(Set.copyOf(order))) {
            throw new IllegalStateException("property set keys changed: " + official.keySet());
        }
        Field itemsField = RecipePropertySet.class.getDeclaredField("items");
        itemsField.setAccessible(true);
        Constructor<RecipePropertySet> constructor = RecipePropertySet.class.getDeclaredConstructor(Set.class);
        constructor.setAccessible(true);
        Map<ResourceKey<RecipePropertySet>, RecipePropertySet> ordered = new LinkedHashMap<>();
        for (ResourceKey<RecipePropertySet> key : order) {
            Set<Holder<Item>> items = (Set<Holder<Item>>) itemsField.get(official.get(key));
            List<Holder<Item>> sorted = new ArrayList<>(items);
            sorted.sort(Comparator.comparingInt(holder -> BuiltInRegistries.ITEM.getId(holder.value())));
            ordered.put(key, constructor.newInstance(new LinkedHashSet<>(sorted)));
        }
        ClientboundUpdateRecipesPacket packet =
                new ClientboundUpdateRecipesPacket(ordered, manager.getSynchronizedStonecutterRecipes());
        ClientboundUpdateRecipesPacket raw = new ClientboundUpdateRecipesPacket(
                official, manager.getSynchronizedStonecutterRecipes());
        JsonObject line = new JsonObject();
        line.addProperty("kind", "update");
        line.addProperty("hex", encode(buffer -> ClientboundUpdateRecipesPacket.STREAM_CODEC.encode(buffer, packet)));
        // 原样编码的长度：换顺序不该改变字节数。
        // The length of the raw encoding: reordering must not change the byte count.
        line.addProperty("rawLength",
                encode(buffer -> ClientboundUpdateRecipesPacket.STREAM_CODEC.encode(buffer, raw)).length() / 2);
        line.addProperty("stonecutter", manager.getSynchronizedStonecutterRecipes().entries().size());
        return line;
    }

    /** 一道配方书题：随机的开局、一批 {@code addRecipes}、一批 {@code removeRecipes}。 */
    @SuppressWarnings("unchecked")
    private static JsonObject bookLine(int index, Random random) throws ReflectiveOperationException {
        List<RecipeHolder<?>> learnable = new ArrayList<>(manager.getLearnableRecipes());
        List<RecipeHolder<?>> all = new ArrayList<>(manager.getRecipes());
        FakePlayer player = FakePlayer.create();
        ServerRecipeBook book = new ServerRecipeBook(manager::listDisplaysForRecipe);
        Field highlightField = ServerRecipeBook.class.getDeclaredField("highlight");
        highlightField.setAccessible(true);
        Set<ResourceKey<Recipe<?>>> highlight = (Set<ResourceKey<Recipe<?>>>) highlightField.get(book);

        JsonArray known = new JsonArray();
        JsonArray highlighted = new JsonArray();
        int knownCount = index == 0 ? 0 : random.nextInt(index % 5 == 0 ? learnable.size() : 60);
        for (int i = 0; i < knownCount; i++) {
            RecipeHolder<?> holder = learnable.get(random.nextInt(learnable.size()));
            book.add(holder.id());
            known.add(holder.id().identifier().toString());
            if (random.nextInt(3) == 0) {
                highlight.add(holder.id());
                highlighted.add(holder.id().identifier().toString());
            }
        }
        // 不在已知里的高亮：初始配方书只看已知，它们不该出现。
        // Highlights outside the known set: the initial book only walks known recipes.
        for (int i = 0, count = random.nextInt(3); i < count; i++) {
            RecipeHolder<?> holder = learnable.get(random.nextInt(learnable.size()));
            highlight.add(holder.id());
            highlighted.add(holder.id().identifier().toString());
        }
        JsonArray open = new JsonArray();
        JsonArray filtering = new JsonArray();
        for (RecipeBookType type : RecipeBookType.values()) {
            boolean isOpen = random.nextBoolean();
            boolean isFiltering = random.nextBoolean();
            book.setBookSetting(type, isOpen, isFiltering);
            open.add(isOpen);
            filtering.add(isFiltering);
        }

        book.sendInitialRecipeBook(player);
        // 加一批：已知的、没学过的、特殊配方、重复的都有。
        // Award a batch: known, new, special and repeated recipes alike.
        List<RecipeHolder<?>> award = new ArrayList<>();
        JsonArray awardIds = new JsonArray();
        for (int i = 0, count = random.nextInt(12); i < count; i++) {
            RecipeHolder<?> holder = random.nextInt(6) == 0
                    ? all.get(random.nextInt(all.size()))
                    : learnable.get(random.nextInt(learnable.size()));
            award.add(holder);
            awardIds.add(holder.id().identifier().toString());
        }
        if (!award.isEmpty() && random.nextBoolean()) {
            award.add(award.get(0));
            awardIds.add(award.get(0).id().identifier().toString());
        }
        // 可学的配方里只有工作台不弹提示（`show_notification: false`），隔几题加一次。
        // Among learnable recipes only the crafting table has no toast; add it now and then.
        if (index % 4 == 1) {
            for (RecipeHolder<?> holder : learnable) {
                if (holder.id().identifier().toString().equals("minecraft:crafting_table")) {
                    award.add(holder);
                    awardIds.add("minecraft:crafting_table");
                }
            }
        }
        int awardCount = book.addRecipes(award, player);
        List<RecipeHolder<?>> take = new ArrayList<>();
        JsonArray takeIds = new JsonArray();
        for (int i = 0, count = random.nextInt(10); i < count; i++) {
            RecipeHolder<?> holder = random.nextBoolean() && !award.isEmpty()
                    ? award.get(random.nextInt(award.size()))
                    : learnable.get(random.nextInt(learnable.size()));
            take.add(holder);
            takeIds.add(holder.id().identifier().toString());
        }
        int takeCount = book.removeRecipes(take, player);
        book.sendInitialRecipeBook(player);

        JsonArray packets = new JsonArray();
        for (Packet<?> packet : player.sent) {
            JsonObject entry = new JsonObject();
            if (packet instanceof ClientboundRecipeBookSettingsPacket settings) {
                entry.addProperty("type", "settings");
                entry.addProperty("hex",
                        encode(buffer -> ClientboundRecipeBookSettingsPacket.STREAM_CODEC.encode(buffer, settings)));
            } else if (packet instanceof ClientboundRecipeBookAddPacket add) {
                ClientboundRecipeBookAddPacket canonical = add;
                if (add.replace()) {
                    List<ClientboundRecipeBookAddPacket.Entry> entries = new ArrayList<>(add.entries());
                    entries.sort(Comparator.comparingInt(e -> e.contents().id().index()));
                    canonical = new ClientboundRecipeBookAddPacket(entries, true);
                }
                ClientboundRecipeBookAddPacket encoded = canonical;
                entry.addProperty("type", "add");
                entry.addProperty("hex",
                        encode(buffer -> ClientboundRecipeBookAddPacket.STREAM_CODEC.encode(buffer, encoded)));
            } else if (packet instanceof ClientboundRecipeBookRemovePacket remove) {
                entry.addProperty("type", "remove");
                entry.addProperty("hex",
                        encode(buffer -> ClientboundRecipeBookRemovePacket.STREAM_CODEC.encode(buffer, remove)));
            } else {
                throw new IllegalStateException("unexpected packet " + packet);
            }
            packets.add(entry);
        }

        JsonObject line = new JsonObject();
        line.addProperty("kind", "book");
        line.addProperty("index", index);
        line.add("known", known);
        line.add("highlight", highlighted);
        line.add("open", open);
        line.add("filtering", filtering);
        line.add("award", awardIds);
        line.add("take", takeIds);
        line.addProperty("awardCount", awardCount);
        line.addProperty("takeCount", takeCount);
        line.add("packets", packets);
        return line;
    }

    private interface Encoder {
        void encode(RegistryFriendlyByteBuf buffer);
    }

    private static String encode(Encoder encoder) {
        RegistryFriendlyByteBuf buffer = new RegistryFriendlyByteBuf(Unpooled.buffer(), registries);
        encoder.encode(buffer);
        byte[] bytes = new byte[buffer.readableBytes()];
        buffer.readBytes(bytes);
        return HexFormat.of().formatHex(bytes);
    }

    private static void write(JsonObject line) {
        OUT.println(line);
    }

    private static Unsafe loadUnsafe() {
        try {
            Field field = Unsafe.class.getDeclaredField("theUnsafe");
            field.setAccessible(true);
            return (Unsafe) field.get(null);
        } catch (ReflectiveOperationException error) {
            throw new IllegalStateException(error);
        }
    }

    @SuppressWarnings("unchecked")
    private static <T> T allocate(Class<T> type) {
        try {
            return (T) UNSAFE.allocateInstance(type);
        } catch (InstantiationException error) {
            throw new IllegalStateException(error);
        }
    }

    /** 假玩家：只有连接（记下发出的包）和进度（没有监听者）会被配方书用到。 */
    private static final class FakePlayer extends ServerPlayer {
        List<Packet<?>> sent;

        private FakePlayer() {
            super(null, null, null, null);
        }

        static FakePlayer create() {
            FakePlayer player = allocate(FakePlayer.class);
            player.sent = new ArrayList<>();
            Recorder recorder = allocate(Recorder.class);
            recorder.sent = player.sent;
            player.connection = recorder;
            return player;
        }

        @Override
        public PlayerAdvancements getAdvancements() {
            return EmptyAdvancements.INSTANCE;
        }
    }

    /** 记下发出的包。 */
    private static final class Recorder extends ServerGamePacketListenerImpl {
        List<Packet<?>> sent;

        private Recorder() {
            super(null, null, null, null);
        }

        @Override
        public void send(Packet<?> packet) {
            sent.add(packet);
        }

        @Override
        public void send(Packet<?> packet, ChannelFutureListener listener) {
            sent.add(packet);
        }
    }

    /** 成就触发器只问有没有监听者。没有的话官方就跳过（同 {@code MenuOracle}）。 */
    private static final class EmptyAdvancements extends PlayerAdvancements {
        static final EmptyAdvancements INSTANCE = allocate(EmptyAdvancements.class);

        private EmptyAdvancements() {
            super(null, null, null, null, null);
        }

        @Override
        public <T extends CriterionTriggerInstance> Map<PlayerAdvancements.TriggerInstanceKey, T> getTriggerMapForType(
                CriterionTrigger<T> type) {
            return null;
        }
    }
}
