class WidgetTest < WidgetCase
  def test_price
    @item.price
  end

  def self.build
    @item.price
  end
end

class OtherTest < Minitest::Test
  def test_price
    @item.price
  end
end
