class HandedTest < WidgetCase
  def setup
    @item = fixture
  end

  def test_price
    @item.price
  end
end

class LoadedTest < WidgetCase
  def setup
    @item = load_item(:basic)
  end
end

class DeepTest < LoadedTest
  def test_price
    @item.price
  end
end
