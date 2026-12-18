class Catalog < Shelf
  def initialize
    super
    @store = :mine
  end

  def store
    @store
  end
end
