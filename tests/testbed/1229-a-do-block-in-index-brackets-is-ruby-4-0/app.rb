class Indexer
  def lookup(table)
    table[fetch_key :id do 1 end]
  end

  def after_lookup
    save_all
  end

  def save_all; end
end
